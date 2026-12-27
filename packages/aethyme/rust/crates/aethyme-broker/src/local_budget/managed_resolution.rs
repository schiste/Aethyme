//! The managed Local resolution route. Only code that has already validated
//! the current conflict source may construct `ValidatedConflict`; that value
//! is consumed by one Immediate transaction which writes the shared charge,
//! root reservation, retained inputs, proof, roots, and attempt binding.

use super::{
    BudgetError, ManagedResolutionCommand, ManagedResolutionOutcome, ManagedResolutionStatus,
    Request, ReservationSpec, State, Units, WorkKind, charge, children, decode, guard, insert,
    objective, project, reject_overrun, rows, sum,
};
use crate::collaboration_archive::{self as archive, ObjectDigest};
use crate::collaboration_capture::OperationId;
use crate::collaboration_gc;
use crate::collaboration_state::CollaborationStore;
use crate::local_target::{self, ControllerOwner};
use crate::local_wave::{self, Wave, WavePhase};
use crate::resolution::{self, ResolutionRequest, Trigger};
use aethyme_contracts::experimental_v0::RecordId;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
#[cfg(test)]
use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::Path;

mod admission;
mod begin;
mod command;
mod dispatch;
mod existing;
mod ids;
mod retained;
mod status;
mod wave_check;

use admission::admit_new;
pub(super) use begin::begin;
use command::command_from_proof;
use command::proof_for_reservation;
use command::same_command_identity;
use dispatch::dispatch_acknowledgement;
use dispatch::parse_state;
use dispatch::wall_clock_ms;
use existing::ReservationProofRow;
use existing::existing_key_status;
use ids::binding_id;
use ids::reservation_nonce;
use ids::reservation_nonce_for;
use ids::validate_digest;
use retained::load_retained_attempt_binding;
use retained::load_retained_reservation;
use status::retained_status;
use wave_check::conflict_trigger_digest;
use wave_check::selected_roots;
use wave_check::verify_current_wave;

const MANAGED_ROUTE: &str = "local_managed_resolution_v1";

/// Data assembled only after the typed current conflict reader validates the
/// wave, request, source wrapper, and frozen plan. Selected roots are derived
/// from that archived plan; policies are read again in the admission transaction.
pub(super) struct ValidatedConflict<'a> {
    pub command: &'a ManagedResolutionCommand,
    pub wave: &'a Wave,
    pub request: &'a ResolutionRequest,
    pub trigger_sha256: &'a str,
    pub selected_roots: &'a BTreeSet<RecordId>,
    pub input_manifest: ObjectDigest,
    pub now_ms: i64,
}

/// An opaque single-use identity produced only after the atomic admission
/// transaction commits. It does not represent measured usage or settlement.
#[derive(Debug)]
struct ResolutionDispatchPermit {
    reservation: RecordId,
    binding_id: RecordId,
    attempt_id: i64,
    async_token: crate::collaboration_capture::OperationId,
    reservation_version: i64,
    shared_attempt: u32,
    owner_target: String,
    owner_issuer: String,
    authority_epoch: crate::local_authority::Epoch,
    wave: RecordId,
    expected_version: i64,
    request: resolution::RecordRef,
    source: resolution::RecordRef,
    manifest: ObjectDigest,
    limits: resolution::DispatchLimits,
    deadline_ms: i64,
    roots: BTreeSet<RecordId>,
}

type AdapterAcknowledge = fn(&ResolutionDispatchPermit) -> Result<(), BudgetError>;

#[cfg(test)]
thread_local! {
    static TEST_ADAPTER: Cell<Option<AdapterAcknowledge>> = const { Cell::new(None) };
    static TEST_AFTER_ADMISSION: Cell<Option<fn(&mut CollaborationStore)>> = const { Cell::new(None) };
}

/// This production build deliberately has no registered paid or external
/// adapter. The function pointer is private so callers cannot supply code.
fn registered_adapter() -> Option<AdapterAcknowledge> {
    #[cfg(test)]
    if let Some(adapter) = TEST_ADAPTER.with(Cell::get) {
        return Some(adapter);
    }
    None
}

#[cfg(test)]
struct TestAdapterRegistration(Option<AdapterAcknowledge>);

#[cfg(test)]
impl Drop for TestAdapterRegistration {
    fn drop(&mut self) {
        TEST_ADAPTER.with(|slot| slot.set(self.0));
    }
}

#[cfg(test)]
fn register_test_adapter(adapter: AdapterAcknowledge) -> TestAdapterRegistration {
    let previous = TEST_ADAPTER.with(|slot| slot.replace(Some(adapter)));
    TestAdapterRegistration(previous)
}

#[cfg(test)]
struct TestAdmissionMutation(Option<fn(&mut CollaborationStore)>);

#[cfg(test)]
impl Drop for TestAdmissionMutation {
    fn drop(&mut self) {
        TEST_AFTER_ADMISSION.with(|slot| slot.set(self.0));
    }
}

#[cfg(test)]
fn register_after_admission(mutation: fn(&mut CollaborationStore)) -> TestAdmissionMutation {
    let previous = TEST_AFTER_ADMISSION.with(|slot| slot.replace(Some(mutation)));
    TestAdmissionMutation(previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration_archive::{CommitOid, RetainedContribution};
    use crate::local_budget::{authorize_objective, configure_project};
    use crate::local_target::{self, RequestedContribution};
    use std::cell::Cell;

    thread_local! {
        static ACKNOWLEDGEMENTS: Cell<u32> = const { Cell::new(0) };
    }

    fn acknowledge(permit: &ResolutionDispatchPermit) -> Result<(), BudgetError> {
        assert!((1..=2).contains(&permit.shared_attempt));
        ACKNOWLEDGEMENTS.with(|count| count.set(count.get() + 1));
        Ok(())
    }

    fn mark_overrun_after_admission(store: &mut CollaborationStore) {
        let updated = store
            .connection()
            .execute(
                "UPDATE local_budget_reservations
                 SET phase='consumption_unknown',attempts=1,version=version+1,
                     receipt=?1,detail='injected overrun between admission and acknowledgement',
                     observed_overrun=?2
                 WHERE target='target' AND nonce=?3 AND phase='reserved'",
                params![
                    reference('c'),
                    serde_json::to_vec(&units(11)).unwrap(),
                    reference('a')
                ],
            )
            .unwrap();
        assert_eq!(updated, 1);
    }

    fn change_project_profile_after_admission(store: &mut CollaborationStore) {
        let (project_key, project_body): (String, Vec<u8>) = store
            .read_connection()
            .query_row(
                "SELECT policy,body FROM local_budget_project WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let mut project: super::super::ProjectRecord =
            super::super::decode(&project_key, &project_body).unwrap();
        project.policy.price_profile = reference('9');
        let project_record = super::super::record(&project).unwrap();
        let project_id = project_record.id();
        assert_eq!(
            store
                .connection()
                .execute(
                    "UPDATE local_budget_project SET policy=?1,body=?2 WHERE singleton=1",
                    params![project_id.as_str(), project_record.canonical_bytes()],
                )
                .unwrap(),
            1
        );

        let (objective_id, objective_key, objective_body): (String, String, Vec<u8>) = store
            .read_connection()
            .query_row(
                "SELECT objective,policy,body FROM local_budget_objectives LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        let mut objective: super::super::ObjectiveRecord =
            super::super::decode(&objective_key, &objective_body).unwrap();
        objective.project_policy = project_id.as_str().to_owned();
        let objective_record = super::super::record(&objective).unwrap();
        assert_eq!(
            store
                .connection()
                .execute(
                    "UPDATE local_budget_objectives SET policy=?1,body=?2 WHERE objective=?3",
                    params![
                        objective_record.id().as_str(),
                        objective_record.canonical_bytes(),
                        objective_id
                    ],
                )
                .unwrap(),
            1
        );
    }

    fn reset_acknowledgements() {
        ACKNOWLEDGEMENTS.with(|count| count.set(0));
    }

    fn acknowledgements() -> u32 {
        ACKNOWLEDGEMENTS.with(Cell::get)
    }

    fn units(value: i64) -> Units {
        Units {
            time_ms: value,
            memory_bytes: value,
            disk_bytes: value,
            model_requests: value,
            input_tokens: value,
            output_tokens: value,
            spend_microunits: value,
            slots: value,
            previews: value,
        }
    }

    fn reference(byte: char) -> String {
        format!("sha256:{}", byte.to_string().repeat(64))
    }

    fn limits() -> resolution::DispatchLimits {
        resolution::DispatchLimits {
            max_manifest_bytes: 1 << 20,
            max_manifest_entries: 64,
            max_file_bytes: 1 << 20,
            max_total_input_bytes: 4 << 20,
            max_response_bytes: 1 << 20,
        }
    }

    fn project_policy() -> super::super::ProjectPolicy {
        super::super::ProjectPolicy {
            authorization: reference('7'),
            price_profile: reference('8'),
            cap: units(10_000),
            recovery_headroom: units(100),
            mandatory_headroom: units(100),
            max_root_reservations: 32,
        }
    }

    fn conflict_fixture() -> (local_target::tests::Fixture, ControllerOwner, Wave) {
        let mut fixture = local_target::tests::Fixture::new();
        let base = fixture.a.base.commit.clone();
        local_target::tests::git(
            fixture._repo.path(),
            &["switch", "-qc", "managed-conflict", base.as_str()],
        );
        std::fs::write(fixture._repo.path().join("one.txt"), "incompatible\n").unwrap();
        local_target::tests::git(
            fixture._repo.path(),
            &["commit", "-qam", "conflicting edit"],
        );
        let tip = CommitOid::parse(&local_target::tests::git(
            fixture._repo.path(),
            &["rev-parse", "HEAD"],
        ))
        .unwrap();
        let conflict: RetainedContribution =
            archive::retain_contribution(&mut fixture.store, fixture._repo.path(), &base, &tip)
                .unwrap();

        let mut spec = fixture.spec();
        spec.contributions.push(RequestedContribution {
            id: "C".into(),
            lineage: conflict.lineage_record_id.to_string(),
            requires: Vec::new(),
            atomic_group: None,
            revision_of: None,
            derived_from: Vec::new(),
        });
        spec.selected = vec!["A".into(), "C".into()];
        let owner =
            local_target::acquire_controller(&mut fixture.store, "target", "appointed").unwrap();
        let revision = local_target::propose_revision(&mut fixture.store, &owner, spec).unwrap();
        local_target::select_revision(&mut fixture.store, &owner, &revision.id).unwrap();
        configure_project(&mut fixture.store, &owner, project_policy()).unwrap();
        authorize_objective(&mut fixture.store, &owner, units(5_000)).unwrap();
        local_wave::available(&mut fixture.store, &owner, "A", 0).unwrap();
        local_wave::available(&mut fixture.store, &owner, "C", 1).unwrap();
        let admission = local_wave::admit(
            &mut fixture.store,
            &owner,
            local_wave::WavePolicy {
                debounce_ms: 0,
                ..local_wave::WavePolicy::default()
            },
            1,
        )
        .unwrap();
        let local_wave::Admission::Frozen(wave) = admission else {
            panic!("expected frozen conflict wave, got {admission:?}");
        };
        let wave = local_wave::compose_with_source(
            &mut fixture.store,
            &owner,
            fixture._repo.path(),
            &wave.id,
        )
        .unwrap()
        .wave;
        assert_eq!(wave.phase, WavePhase::Blocked);
        assert!(wave.resolution_request.is_some());
        assert!(wave.composition_source.is_some());
        (fixture, owner, wave)
    }

    fn command(store: &CollaborationStore, wave: &Wave) -> ManagedResolutionCommand {
        ManagedResolutionCommand {
            wave: wave.id.clone(),
            expected_version: local_target::status(store, &wave.spec.target)
                .unwrap()
                .version,
            request: wave.resolution_request.clone().unwrap(),
            source: wave.composition_source.clone().unwrap(),
            client_key: OperationId::mint().unwrap(),
            envelope: units(10),
            limits: limits(),
            deadline_ms: wall_clock_ms().unwrap() + 60_000,
        }
    }

    fn resolution_attempt_snapshot(
        store: &CollaborationStore,
        client_key: &str,
    ) -> Vec<rusqlite::types::Value> {
        let connection = store.read_connection();
        let mut statement = connection
            .prepare("SELECT * FROM resolution_attempts WHERE client_key=?1")
            .unwrap();
        let column_count = statement.column_count();
        statement
            .query_row([client_key], |row| {
                let mut values = Vec::with_capacity(column_count);
                for index in 0..column_count {
                    values.push(row.get::<_, rusqlite::types::Value>(index)?);
                }
                Ok(values)
            })
            .unwrap()
    }

    type WriteSnapshot = (i64, i64, i64, i64, i64, i64, i64, i64);

    fn write_snapshot(store: &CollaborationStore, target: &str) -> WriteSnapshot {
        store
            .read_connection()
            .query_row(
                "SELECT
                    (SELECT count(*) FROM local_budget_reservations),
                    (SELECT count(*) FROM resolution_attempts),
                    (SELECT count(*) FROM local_resolution_reservation_proofs),
                    (SELECT count(*) FROM local_resolution_reservation_roots),
                    (SELECT count(*) FROM local_managed_resolution_attempt_bindings),
                    (SELECT count(*) FROM object_pins WHERE holder LIKE 'resolution:%'),
                    (SELECT count(*) FROM reader_leases WHERE holder LIKE 'resolution:%'),
                    (SELECT version FROM local_targets WHERE target=?1)",
                [target],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .unwrap()
    }

    #[test]
    fn empty_production_registry_refuses_before_any_managed_write() {
        let (mut fixture, owner, wave) = conflict_fixture();
        let command = command(&fixture.store, &wave);
        let request =
            resolution::load_request(&mut fixture.store, fixture._repo.path(), &command.request)
                .unwrap();
        let (manifest, _) =
            resolution::build_input_manifest(&fixture.store, &request, command.limits).unwrap();
        let manifest_digest = ObjectDigest::of(&manifest);
        assert!(archive::read_object(&fixture.store, &manifest_digest).is_err());
        let before = write_snapshot(&fixture.store, owner.target());

        let outcome = begin(&mut fixture.store, fixture._repo.path(), &owner, &command).unwrap();

        assert_eq!(outcome, ManagedResolutionOutcome::AdapterUnavailable);
        assert_eq!(write_snapshot(&fixture.store, owner.target()), before);
        assert!(archive::read_object(&fixture.store, &manifest_digest).is_err());
    }

    #[test]
    fn registered_test_adapter_charges_once_and_retries_are_status_only() {
        let (mut fixture, owner, wave) = conflict_fixture();
        let command = command(&fixture.store, &wave);
        let before = write_snapshot(&fixture.store, owner.target());
        reset_acknowledgements();
        let _adapter = register_test_adapter(acknowledge);

        let first = begin(&mut fixture.store, fixture._repo.path(), &owner, &command).unwrap();
        let ManagedResolutionOutcome::DispatchAcknowledged(status) = first else {
            panic!("expected private fake acknowledgement, got {first:?}");
        };
        assert_eq!(status.phase, State::CompletionPending);
        assert_eq!(status.reservation_attempt, 1);
        assert_eq!(status.shared_attempt, 1);
        assert_eq!(status.async_state, "dispatching");
        assert_eq!(acknowledgements(), 1);
        let admitted = write_snapshot(&fixture.store, owner.target());
        assert_eq!(admitted.0, before.0 + 1);
        assert_eq!(admitted.1, before.1 + 1);
        assert_eq!(admitted.2, before.2 + 1);
        assert_eq!(admitted.3, before.3 + 2);
        assert_eq!(admitted.4, before.4 + 1);

        let retry = begin(&mut fixture.store, fixture._repo.path(), &owner, &command).unwrap();
        assert_eq!(retry, ManagedResolutionOutcome::StatusOnly(status.clone()));
        assert_eq!(acknowledgements(), 1);
        assert_eq!(write_snapshot(&fixture.store, owner.target()), admitted);

        let mut distinct_key = command.clone();
        distinct_key.client_key = OperationId::mint().unwrap();
        let held = begin(
            &mut fixture.store,
            fixture._repo.path(),
            &owner,
            &distinct_key,
        );
        assert!(matches!(held, Err(BudgetError::Pending)));
        assert_eq!(acknowledgements(), 1);
        assert_eq!(write_snapshot(&fixture.store, owner.target()), admitted);

        let root =
            crate::collaboration_state::CollaborationRoot::under_host_state(fixture._host.path());
        let project_key =
            crate::collaboration_state::ProjectKey::parse("local-target-test").unwrap();
        drop(fixture.store);
        fixture.store = CollaborationStore::open(&root, &project_key, &[]).unwrap();
        let after_reopen = begin(
            &mut fixture.store,
            fixture._repo.path(),
            &owner,
            &distinct_key,
        );
        assert!(matches!(after_reopen, Err(BudgetError::Pending)));
        assert_eq!(acknowledgements(), 1);
        assert_eq!(write_snapshot(&fixture.store, owner.target()), admitted);

        let target = owner.target().to_owned();
        let issuer = owner.issuer().to_owned();
        let previous_epoch = owner.authority_epoch().clone();
        let frozen = crate::local_authority::freeze(
            &mut fixture.store,
            &previous_epoch,
            "verify retained managed key after authority rotation",
        )
        .unwrap();
        crate::local_authority::resume(&mut fixture.store, &frozen.epoch).unwrap();
        drop(owner);
        let current_owner =
            local_target::acquire_controller(&mut fixture.store, &target, &issuer).unwrap();
        assert_ne!(current_owner.authority_epoch(), &previous_epoch);
        let after_epoch_rotation = write_snapshot(&fixture.store, &target);

        let retained_after_epoch = begin(
            &mut fixture.store,
            fixture._repo.path(),
            &current_owner,
            &command,
        )
        .unwrap();
        let ManagedResolutionOutcome::StatusOnly(retained_after_epoch) = retained_after_epoch
        else {
            panic!(
                "expected retained status after authority rotation, got {retained_after_epoch:?}"
            );
        };
        assert_eq!(retained_after_epoch.phase, State::ConsumptionUnknown);
        assert_eq!(retained_after_epoch.async_state, "dispatching");
        assert_eq!(acknowledgements(), 1);
        assert_eq!(
            write_snapshot(&fixture.store, &target),
            after_epoch_rotation
        );

        let mut changed = command.clone();
        changed.envelope = units(11);
        assert!(matches!(
            begin(
                &mut fixture.store,
                fixture._repo.path(),
                &current_owner,
                &changed
            ),
            Err(BudgetError::Immutable)
        ));
        assert_eq!(acknowledgements(), 1);
        assert_eq!(
            write_snapshot(&fixture.store, &target),
            after_epoch_rotation
        );
    }

    #[test]
    fn unresolved_managed_superset_blocks_new_admission_without_managed_ledger_writes() {
        let (mut fixture, subset_owner, subset_wave) = conflict_fixture();
        let base = fixture.a.base.commit.clone();
        local_target::tests::git(
            fixture._repo.path(),
            &["switch", "-qc", "managed-superset", base.as_str()],
        );
        std::fs::write(
            fixture._repo.path().join("one.txt"),
            "another incompatible edit\n",
        )
        .unwrap();
        local_target::tests::git(
            fixture._repo.path(),
            &["commit", "-qam", "another conflict"],
        );
        let tip = CommitOid::parse(&local_target::tests::git(
            fixture._repo.path(),
            &["rev-parse", "HEAD"],
        ))
        .unwrap();
        let additional: RetainedContribution =
            archive::retain_contribution(&mut fixture.store, fixture._repo.path(), &base, &tip)
                .unwrap();

        let subset_revision = local_target::status(&fixture.store, subset_owner.target())
            .unwrap()
            .revision
            .unwrap();
        let mut superset_spec = local_target::load_revision(&fixture.store, &subset_revision)
            .unwrap()
            .spec;
        superset_spec.contributions.push(RequestedContribution {
            id: "D".into(),
            lineage: additional.lineage_record_id.to_string(),
            requires: Vec::new(),
            atomic_group: None,
            revision_of: None,
            derived_from: Vec::new(),
        });
        superset_spec.selected = vec!["A".into(), "C".into(), "D".into()];

        let superset_owner = local_target::acquire_controller(
            &mut fixture.store,
            "managed-superset-target",
            subset_owner.issuer(),
        )
        .unwrap();
        let revision =
            local_target::propose_revision(&mut fixture.store, &superset_owner, superset_spec)
                .unwrap();
        local_target::select_revision(&mut fixture.store, &superset_owner, &revision.id).unwrap();
        local_wave::available(&mut fixture.store, &superset_owner, "A", 0).unwrap();
        local_wave::available(&mut fixture.store, &superset_owner, "C", 1).unwrap();
        local_wave::available(&mut fixture.store, &superset_owner, "D", 2).unwrap();
        let admission = local_wave::admit(
            &mut fixture.store,
            &superset_owner,
            local_wave::WavePolicy {
                debounce_ms: 0,
                ..local_wave::WavePolicy::default()
            },
            2,
        )
        .unwrap();
        let local_wave::Admission::Frozen(wave) = admission else {
            panic!("expected frozen superset conflict wave, got {admission:?}");
        };
        let superset_wave = local_wave::compose_with_source(
            &mut fixture.store,
            &superset_owner,
            fixture._repo.path(),
            &wave.id,
        )
        .unwrap()
        .wave;
        assert_eq!(superset_wave.phase, WavePhase::Blocked);
        assert!(superset_wave.resolution_request.is_some());

        let superset_command = command(&fixture.store, &superset_wave);
        let subset_command = command(&fixture.store, &subset_wave);
        let superset_request = resolution::load_request(
            &mut fixture.store,
            fixture._repo.path(),
            &superset_command.request,
        )
        .unwrap();
        let subset_request = resolution::load_request(
            &mut fixture.store,
            fixture._repo.path(),
            &subset_command.request,
        )
        .unwrap();
        let (_, superset_kind, superset_members, superset_paths) =
            superset_request.managed_decision_fields();
        let (_, subset_kind, subset_members, subset_paths) =
            subset_request.managed_decision_fields();
        assert_eq!(subset_kind, superset_kind);
        let decision_set = |raw: &str| {
            raw.split('\n')
                .map(str::to_owned)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let subset_members = decision_set(&subset_members);
        let superset_members = decision_set(&superset_members);
        assert!(subset_members.is_subset(&superset_members));
        assert!(subset_members.len() < superset_members.len());
        assert_eq!(decision_set(&subset_paths), decision_set(&superset_paths));

        reset_acknowledgements();
        let _adapter = register_test_adapter(acknowledge);
        let first = begin(
            &mut fixture.store,
            fixture._repo.path(),
            &superset_owner,
            &superset_command,
        )
        .unwrap();
        let ManagedResolutionOutcome::DispatchAcknowledged(status) = first else {
            panic!("expected first superset acknowledgement, got {first:?}");
        };
        assert_eq!(status.async_state, "dispatching");
        assert_eq!(acknowledgements(), 1);
        let attempt_before =
            resolution_attempt_snapshot(&fixture.store, superset_command.client_key.as_str());

        // `begin` durably stores the input manifest before checking the pending
        // decision. Prime the exact object so the oracle below measures managed
        // ledger writes; also verify the manifest bytes survive the pending refusal.
        let (subset_manifest_bytes, subset_manifest) = resolution::build_input_manifest(
            &fixture.store,
            &subset_request,
            subset_command.limits,
        )
        .unwrap();
        let subset_manifest_object =
            archive::put_object(&fixture.store, &subset_manifest_bytes).unwrap();
        assert_eq!(subset_manifest_object.hex(), subset_manifest.sha256);
        assert_eq!(
            archive::read_object(&fixture.store, &subset_manifest_object).unwrap(),
            subset_manifest_bytes
        );
        let before = write_snapshot(&fixture.store, subset_owner.target());
        let mut distinct = subset_command;
        distinct.client_key = OperationId::mint().unwrap();
        let outcome = begin(
            &mut fixture.store,
            fixture._repo.path(),
            &subset_owner,
            &distinct,
        );
        assert!(matches!(outcome, Err(BudgetError::Pending)), "{outcome:?}");
        assert_eq!(acknowledgements(), 1);
        assert_eq!(
            write_snapshot(&fixture.store, subset_owner.target()),
            before
        );
        assert_eq!(
            resolution_attempt_snapshot(&fixture.store, superset_command.client_key.as_str()),
            attempt_before
        );
        assert_eq!(
            archive::read_object(&fixture.store, &subset_manifest_object).unwrap(),
            subset_manifest_bytes
        );
    }

    #[test]
    fn managed_charge_uses_manual_comparable_attempt_count() {
        let (mut fixture, owner, wave) = conflict_fixture();
        let command = command(&fixture.store, &wave);
        let manual_key = OperationId::mint().unwrap();
        resolution::begin_attempt(
            &mut fixture.store,
            fixture._repo.path(),
            &command.request,
            "manual-comparable-attempt",
            manual_key.as_str(),
            command.limits,
        )
        .unwrap();
        reset_acknowledgements();
        let _adapter = register_test_adapter(acknowledge);

        let outcome = begin(&mut fixture.store, fixture._repo.path(), &owner, &command).unwrap();

        let ManagedResolutionOutcome::DispatchAcknowledged(status) = outcome else {
            panic!("expected second shared comparable attempt, got {outcome:?}");
        };
        assert_eq!(status.shared_attempt, 2);
        assert_eq!(status.reservation_attempt, 1);
        assert_eq!(acknowledgements(), 1);
        let managed_rows: i64 = fixture
            .store
            .read_connection()
            .query_row(
                "SELECT count(*) FROM resolution_attempts
                 WHERE resolver='local-managed-resolution' AND client_key=?1",
                [command.client_key.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(managed_rows, 1);
    }

    #[test]
    fn exhausted_manual_shared_cap_does_not_create_local_reservation() {
        let (mut fixture, owner, wave) = conflict_fixture();
        let command = command(&fixture.store, &wave);
        for session in ["manual-first", "manual-second"] {
            let key = OperationId::mint().unwrap();
            resolution::begin_attempt(
                &mut fixture.store,
                fixture._repo.path(),
                &command.request,
                session,
                key.as_str(),
                command.limits,
            )
            .unwrap();
        }
        let before = write_snapshot(&fixture.store, owner.target());
        reset_acknowledgements();
        let _adapter = register_test_adapter(acknowledge);

        let result = begin(&mut fixture.store, fixture._repo.path(), &owner, &command);

        assert!(matches!(result, Err(BudgetError::AttemptsExhausted)));
        assert_eq!(acknowledgements(), 0);
        assert_eq!(write_snapshot(&fixture.store, owner.target()), before);
    }

    #[test]
    fn binding_insert_failure_rolls_back_charge_reservation_and_retention_rows() {
        let (mut fixture, owner, wave) = conflict_fixture();
        let command = command(&fixture.store, &wave);
        let before = write_snapshot(&fixture.store, owner.target());
        fixture
            .store
            .connection()
            .execute_batch(
                "CREATE TEMP TRIGGER reject_managed_binding
                 BEFORE INSERT ON main.local_managed_resolution_attempt_bindings
                 BEGIN SELECT RAISE(ABORT, 'injected binding failure'); END;",
            )
            .unwrap();
        reset_acknowledgements();
        let _adapter = register_test_adapter(acknowledge);

        let result = begin(&mut fixture.store, fixture._repo.path(), &owner, &command);

        assert!(result.is_err());
        assert_eq!(acknowledgements(), 0);
        assert_eq!(write_snapshot(&fixture.store, owner.target()), before);
        fixture
            .store
            .connection()
            .execute_batch("DROP TRIGGER reject_managed_binding")
            .unwrap();
    }

    #[test]
    fn acknowledgement_rechecks_overrun_after_admission_commit() {
        let (mut fixture, owner, wave) = conflict_fixture();
        let command = command(&fixture.store, &wave);
        let now_ms = wall_clock_ms().unwrap();
        super::super::reserve(
            &mut fixture.store,
            &owner,
            &wave.id,
            Request {
                nonce: reference('a'),
                recipe: command.request.id.as_str().to_owned(),
                kind: WorkKind::Recovery,
                units: units(10),
                max_attempts: 1,
                deadline_ms: now_ms + 60_000,
            },
            now_ms,
        )
        .unwrap();
        let before = write_snapshot(&fixture.store, owner.target());
        reset_acknowledgements();
        let _adapter = register_test_adapter(acknowledge);
        let _mutation = register_after_admission(mark_overrun_after_admission);

        let result = begin(&mut fixture.store, fixture._repo.path(), &owner, &command);

        assert!(matches!(
            result,
            Err(BudgetError::Capacity("unreconciled overrun"))
        ));
        assert_eq!(acknowledgements(), 0);
        let after = write_snapshot(&fixture.store, owner.target());
        assert_eq!(after.0, before.0 + 1);
        assert_eq!(after.1, before.1 + 1);
        assert_eq!(after.2, before.2 + 1);
        assert_eq!(after.4, before.4 + 1);
    }

    #[test]
    fn acknowledgement_rechecks_exact_project_policy_after_admission_commit() {
        let (mut fixture, owner, wave) = conflict_fixture();
        let command = command(&fixture.store, &wave);
        let before = write_snapshot(&fixture.store, owner.target());
        reset_acknowledgements();
        let _adapter = register_test_adapter(acknowledge);
        let _mutation = register_after_admission(change_project_profile_after_admission);

        let result = begin(&mut fixture.store, fixture._repo.path(), &owner, &command);

        assert!(matches!(result, Err(BudgetError::Stale)));
        assert_eq!(acknowledgements(), 0);
        let after = write_snapshot(&fixture.store, owner.target());
        assert_eq!(after.0, before.0 + 1);
        assert_eq!(after.1, before.1 + 1);
        assert_eq!(after.2, before.2 + 1);
        assert_eq!(after.4, before.4 + 1);
    }
}
