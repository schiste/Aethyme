//! Explicit operator commands; all native capabilities are acquired locally.

use super::*;
use crate::collaboration_state::{CollaborationSnapshot, inspect_for_repository};
use crate::{
    collaboration_capture as capture, collaboration_sensitive as response,
    execution_verifier as verifier, local_authority as authority, local_budget as budget,
    local_capture_notice as notices, local_handoff as handoff, local_restore as restore,
    local_target as target,
};
use rusqlite::OptionalExtension;
use std::collections::BTreeMap;

mod authority_errors;
mod budget_commands;
mod capture_commands;
mod errors;
mod export;
mod flags;
mod handoff_commands;
mod native_gate;
mod records;
mod service;
mod target_run;
mod targets;
mod verifier_setup;
mod verifier_status;

use authority_errors::authority_error;
use authority_errors::native_gate_error;
pub(super) use authority_errors::target_error;
pub(super) use budget_commands::budget_objective_authorize;
pub(super) use budget_commands::budget_project_configure;
pub(super) use budget_commands::budget_status;
pub(super) use capture_commands::capture_notice;
pub(super) use capture_commands::capture_release;
use errors::io;
pub(super) use errors::observe;
use errors::require_table;
use errors::sqlite;
use export::ResourceAppointment;
pub(super) use export::export;
use export::read_operator;
pub(super) use export::read_operator_bytes;
#[cfg(test)]
use handoff_commands::handoff_observation;
pub(super) use handoff_commands::handoff_show;
pub(super) use handoff_commands::stop;
pub(super) use handoff_commands::sync_status;
pub(super) use native_gate::native_gate_retention;
pub(super) use native_gate::target_change;
pub(super) use records::existing_owner;
use records::parse_record;
use records::read_spec;
pub(super) use records::version;
pub(super) use service::service_status;
#[cfg(test)]
use service::service_status_for_store;
pub(super) use target_run::target_run;
pub(super) use target_run::unsupported;
pub(super) use targets::authority_status;
pub(super) use targets::target_status;
pub(super) use verifier_setup::verifier_configure;
pub(super) use verifier_setup::verifier_policy_id;
pub(super) use verifier_setup::verifier_prepare;
pub(super) use verifier_status::verifier_revoke;
pub(super) use verifier_status::verifier_status;

const MAX_ARGUMENTS: usize = 512;

const MAX_SPEC: u64 = 256 * 1024;

pub(super) struct Flags<'a>(BTreeMap<&'a str, Vec<&'a str>>);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration_state::inspect_at;
    use crate::local_target::tests::Fixture;
    use aethyme_contracts::experimental_v0::Record;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct ServiceStatusSnapshot {
        id: String,
        target: String,
        revision: String,
        epoch: String,
        nonce: String,
        state: String,
        body: Vec<u8>,
        report: Option<Vec<u8>>,
    }

    fn service_status_snapshot(store: &CollaborationStore) -> Vec<ServiceStatusSnapshot> {
        let mut statement = store
            .read_connection()
            .prepare(
                "SELECT id,target,revision,epoch,nonce,state,body,report FROM local_controller_services ORDER BY id",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok(ServiceStatusSnapshot {
                    id: row.get(0)?,
                    target: row.get(1)?,
                    revision: row.get(2)?,
                    epoch: row.get(3)?,
                    nonce: row.get(4)?,
                    state: row.get(5)?,
                    body: row.get(6)?,
                    report: row.get(7)?,
                })
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    fn service_status_record(
        target_name: &str,
        revision: &str,
        epoch: &str,
        nonce: &str,
        marker: Option<&str>,
    ) -> Record {
        let mut value = json!({
            "schema": crate::local_controller::service::SERVICE_SCHEMA.name,
            "spec": {
                "target": target_name,
                "revision": revision,
                "epoch": epoch,
                "policy": {"nonce": nonce},
            }
        });
        if let Some(marker) = marker {
            value["spec"]["status_test_marker"] = json!(marker);
        }
        Record::decode(
            &serde_json::to_vec(&value).unwrap(),
            &[&crate::local_controller::service::SERVICE_SCHEMA],
        )
        .unwrap()
    }

    fn insert_service_status_row(
        store: &mut CollaborationStore,
        target_name: &str,
        revision: &str,
        epoch: &str,
        nonce: &str,
        state: &str,
    ) -> String {
        let record = service_status_record(target_name, revision, epoch, nonce, None);
        let id = record.id().to_string();
        let report = match state {
            "dispatching" => None,
            "held" | "completed" => Some(
                serde_json::to_vec(&json!({
                    "appointment": id,
                    "target": target_name,
                    "revision": revision,
                    "epoch": epoch,
                    "ticks": 1,
                    "completions": [],
                    "outcome": if state == "held" { "held" } else { "completion_allowance" },
                    "detail": null,
                }))
                .unwrap(),
            ),
            _ => panic!("test service state must be a known persisted state"),
        };
        store
            .connection()
            .execute(
                "INSERT INTO local_controller_services(id,target,revision,epoch,nonce,body,state,report) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                (
                    id.as_str(),
                    target_name,
                    revision,
                    epoch,
                    nonce,
                    record.canonical_bytes(),
                    state,
                    report,
                ),
            )
            .unwrap();
        id
    }

    fn select_initial_target(fixture: &mut Fixture) -> (String, crate::local_authority::Epoch) {
        let owner = target::acquire_controller(&mut fixture.store, "T", "operator").unwrap();
        let spec = fixture.spec();
        let proposal = target::propose_revision(&mut fixture.store, &owner, spec).unwrap();
        target::select_revision(&mut fixture.store, &owner, &proposal.id).unwrap();
        let epoch = authority::status(&fixture.store).unwrap().epoch;
        (proposal.id.to_string(), epoch)
    }

    #[test]
    fn operator_bytes_enforce_exact_cap_and_reject_overflow_before_open() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.json");
        std::fs::write(&input, b"data").unwrap();
        let path = input.to_str().unwrap();
        assert_eq!(read_operator_bytes(path, 4).unwrap(), b"data");
        assert!(read_operator_bytes(path, 3).is_err());
        let error = read_operator_bytes("/does/not/exist", u64::MAX).unwrap_err();
        assert_eq!(error.code, "usage");
        assert!(error.message.contains("byte limit is too large"));
        #[cfg(unix)]
        {
            let link = dir.path().join("link.json");
            std::os::unix::fs::symlink(&input, &link).unwrap();
            assert!(read_operator_bytes(link.to_str().unwrap(), 4).is_err());
        }
    }

    #[test]
    fn lifecycle_flags_reject_duplicates_unknowns_and_unbounded_input() {
        assert!(Flags::parse(&["--target", "A", "--target", "B"], &["--target"], &[]).is_err());
        assert!(Flags::parse(&["--unknown", "A"], &["--target"], &[]).is_err());
        assert!(Flags::parse(&["--target"], &["--target"], &[]).is_err());
        assert!(Flags::parse(&["--target", "--issuer"], &["--target"], &[]).is_err());
        let long = "x".repeat(4097);
        assert!(Flags::parse(&["--target", &long], &["--target"], &[]).is_err());
        let valid = Flags::parse(
            &["--source", "A", "--source", "B", "--target", "T"],
            &["--source", "--target"],
            &["--source"],
        )
        .unwrap();
        assert_eq!(valid.many("--source"), vec!["A", "B"]);
        assert_eq!(valid.one("--target").unwrap(), "T");
    }

    #[test]
    fn service_status_nonce_recovers_unknown_appointment_after_lost_output_without_replay() {
        let mut fixture = Fixture::new();
        let (first_revision, first_epoch) = select_initial_target(&mut fixture);
        let lost_output_nonce = "lost-output-appointment-v1";
        let lost_output_appointment = insert_service_status_row(
            &mut fixture.store,
            "T",
            &first_revision,
            first_epoch.as_str(),
            lost_output_nonce,
            "dispatching",
        );

        let before_lookup = service_status_snapshot(&fixture.store);
        let unknown = service_status_for_store(
            &fixture.store,
            "T",
            "operator",
            None,
            Some(lost_output_nonce),
        )
        .unwrap()
        .0;
        assert_eq!(unknown["appointment"], lost_output_appointment);
        assert_eq!(unknown["lookup"], "nonce");
        assert_eq!(unknown["nonce"], lost_output_nonce);
        assert_eq!(unknown["state"], "unknown");
        assert_eq!(unknown["report"], serde_json::Value::Null);
        assert_eq!(unknown["reconciliation_required"], true);
        assert_eq!(unknown["automatic_replay"], false);
        assert_eq!(service_status_snapshot(&fixture.store), before_lookup);

        let by_id = service_status_for_store(
            &fixture.store,
            "T",
            "operator",
            Some(&RecordId::parse(&lost_output_appointment).unwrap()),
            None,
        )
        .unwrap()
        .0;
        assert_eq!(by_id["appointment"], lost_output_appointment);
        assert_eq!(by_id["lookup"], "appointment");
        let other_owner =
            target::acquire_controller(&mut fixture.store, "other-target", "operator").unwrap();
        drop(other_owner);
        assert_eq!(
            service_status_for_store(
                &fixture.store,
                "other-target",
                "operator",
                Some(&RecordId::parse(&lost_output_appointment).unwrap()),
                None,
            )
            .unwrap_err()
            .code,
            "appointment_target_mismatch"
        );

        assert_eq!(
            service_status_for_store(
                &fixture.store,
                "T",
                "operator",
                None,
                Some("missing-appointment"),
            )
            .unwrap_err()
            .code,
            "appointment_missing"
        );
        assert_eq!(
            service_status_for_store(
                &fixture.store,
                "T",
                "wrong-issuer",
                None,
                Some(lost_output_nonce),
            )
            .unwrap_err()
            .code,
            "issuer_mismatch"
        );
        assert_eq!(
            service_status_for_store(
                &fixture.store,
                "missing-target",
                "operator",
                None,
                Some(lost_output_nonce),
            )
            .unwrap_err()
            .code,
            "target_missing"
        );
        let selector_error = service_status(
            Path::new("/unused-before-selector-validation"),
            &[
                "--target",
                "T",
                "--issuer",
                "operator",
                "--appointment",
                &lost_output_appointment,
                "--nonce",
                lost_output_nonce,
            ],
        )
        .unwrap_err();
        assert_eq!(selector_error.exit, exit_status::USAGE);
        assert_eq!(
            selector_error.message,
            "exactly one of --appointment and --nonce is required"
        );
        let missing_selector = service_status(
            Path::new("/unused-before-selector-validation"),
            &["--target", "T", "--issuer", "operator"],
        )
        .unwrap_err();
        assert_eq!(missing_selector.exit, exit_status::USAGE);
        let invalid_nonce = service_status(
            Path::new("/unused-before-selector-validation"),
            &[
                "--target",
                "T",
                "--issuer",
                "operator",
                "--nonce",
                "contains space",
            ],
        )
        .unwrap_err();
        assert_eq!(invalid_nonce.exit, exit_status::USAGE);
        assert_eq!(
            invalid_nonce.message,
            "--nonce must be a 1..=128 character service nonce"
        );

        let frozen = authority::freeze(
            &mut fixture.store,
            &first_epoch,
            "test historical service status after authority rotation",
        )
        .unwrap();
        assert_ne!(frozen.epoch, first_epoch);
        let historical = service_status_for_store(
            &fixture.store,
            "T",
            "operator",
            None,
            Some(lost_output_nonce),
        )
        .unwrap()
        .0;
        assert_eq!(historical["appointment"], lost_output_appointment);
        assert_eq!(historical["revision"], first_revision);
        assert_eq!(historical["epoch"], first_epoch.as_str());
        assert_eq!(historical["state"], "unknown");
        assert_eq!(historical["automatic_replay"], false);
    }

    #[test]
    fn service_status_nonce_reads_completed_history_across_revisions_and_epochs() {
        let mut fixture = Fixture::new();
        let (first_revision, first_epoch) = select_initial_target(&mut fixture);
        let history_nonce = "completed-historical-service-v1";
        insert_service_status_row(
            &mut fixture.store,
            "T",
            &first_revision,
            first_epoch.as_str(),
            history_nonce,
            "completed",
        );

        let owner = target::acquire_controller(&mut fixture.store, "T", "operator").unwrap();
        let mut next_spec = fixture.spec();
        next_spec.objective = "historical status after a new revision".into();
        next_spec.selected.push("B".into());
        let next_revision =
            target::propose_revision(&mut fixture.store, &owner, next_spec).unwrap();
        target::select_revision(&mut fixture.store, &owner, &next_revision.id).unwrap();
        assert_ne!(next_revision.id.as_str(), first_revision);

        let ambiguous_nonce = "same-nonce-across-revisions-and-epochs";
        insert_service_status_row(
            &mut fixture.store,
            "T",
            &first_revision,
            first_epoch.as_str(),
            ambiguous_nonce,
            "completed",
        );
        let second_epoch = format!("sha256:{}", "9".repeat(64));
        insert_service_status_row(
            &mut fixture.store,
            "T",
            next_revision.id.as_str(),
            &second_epoch,
            ambiguous_nonce,
            "completed",
        );
        assert_eq!(
            service_status_for_store(&fixture.store, "T", "operator", None, Some(ambiguous_nonce),)
                .unwrap_err()
                .code,
            "appointment_ambiguous"
        );
        drop(owner);

        let frozen = authority::freeze(
            &mut fixture.store,
            &first_epoch,
            "test completed historical service status after authority rotation",
        )
        .unwrap();
        assert_ne!(frozen.epoch, first_epoch);
        let current = target::status(&fixture.store, "T").unwrap();
        assert_eq!(
            current.revision.unwrap().as_str(),
            next_revision.id.as_str()
        );
        let historical =
            service_status_for_store(&fixture.store, "T", "operator", None, Some(history_nonce))
                .unwrap()
                .0;
        assert_eq!(historical["revision"], first_revision);
        assert_eq!(historical["epoch"], first_epoch.as_str());
        assert_eq!(historical["state"], "completed");
        assert_eq!(historical["report"]["outcome"], "completion_allowance");
        assert_eq!(historical["automatic_replay"], false);
    }

    #[test]
    fn service_status_rejects_corrupt_body_index_bindings_without_writes() {
        let mut fixture = Fixture::new();
        let (first_revision, first_epoch) = select_initial_target(&mut fixture);
        let owner = target::acquire_controller(&mut fixture.store, "T", "operator").unwrap();
        let mut next_spec = fixture.spec();
        next_spec.objective = "second revision for status corruption control".into();
        let next_revision =
            target::propose_revision(&mut fixture.store, &owner, next_spec).unwrap();
        target::select_revision(&mut fixture.store, &owner, &next_revision.id).unwrap();
        drop(owner);
        let other_owner =
            target::acquire_controller(&mut fixture.store, "other-target", "operator").unwrap();
        drop(other_owner);

        let nonce = "corrupt-binding-status-v1";
        let appointment = insert_service_status_row(
            &mut fixture.store,
            "T",
            &first_revision,
            first_epoch.as_str(),
            nonce,
            "dispatching",
        );
        let alternate_id = service_status_record(
            "T",
            &first_revision,
            first_epoch.as_str(),
            nonce,
            Some("different canonical body"),
        )
        .id()
        .to_string();

        let canonical_body = service_status_snapshot(&fixture.store)[0].body.clone();
        let corruptions = [
            (
                "target",
                "UPDATE local_controller_services SET target='other-target' WHERE id=?1",
            ),
            (
                "noncanonical_body",
                "UPDATE local_controller_services SET body=?2 WHERE id=?1",
            ),
            (
                "revision",
                "UPDATE local_controller_services SET revision=?2 WHERE id=?1",
            ),
            (
                "epoch",
                "UPDATE local_controller_services SET epoch=?2 WHERE id=?1",
            ),
            (
                "nonce",
                "UPDATE local_controller_services SET nonce=?2 WHERE id=?1",
            ),
            (
                "id",
                "UPDATE local_controller_services SET id=?2 WHERE id=?1",
            ),
        ];
        for (field, update) in corruptions {
            match field {
                "target" => {
                    fixture
                        .store
                        .connection()
                        .execute(update, [appointment.as_str()])
                        .unwrap();
                }
                "noncanonical_body" => {
                    let parsed: serde_json::Value =
                        serde_json::from_slice(&canonical_body).unwrap();
                    let noncanonical_body = serde_json::to_vec_pretty(&parsed).unwrap();
                    let decoded = Record::decode(
                        &noncanonical_body,
                        &[&crate::local_controller::service::SERVICE_SCHEMA],
                    )
                    .unwrap();
                    assert_eq!(decoded.id().as_str(), appointment);
                    assert_ne!(decoded.canonical_bytes(), noncanonical_body);
                    fixture
                        .store
                        .connection()
                        .execute(update, (appointment.as_str(), noncanonical_body))
                        .unwrap();
                }
                "revision" => {
                    fixture
                        .store
                        .connection()
                        .execute(update, (appointment.as_str(), next_revision.id.as_str()))
                        .unwrap();
                }
                "epoch" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            update,
                            (appointment.as_str(), format!("sha256:{}", "8".repeat(64))),
                        )
                        .unwrap();
                }
                "nonce" => {
                    fixture
                        .store
                        .connection()
                        .execute(update, (appointment.as_str(), "different-status-nonce"))
                        .unwrap();
                }
                "id" => {
                    fixture
                        .store
                        .connection()
                        .execute(update, (appointment.as_str(), alternate_id.as_str()))
                        .unwrap();
                }
                _ => unreachable!(),
            }

            let before = service_status_snapshot(&fixture.store);
            assert_eq!(before.len(), 1, "corrupted {field} row count");
            assert_eq!(before[0].state, "dispatching", "corrupted {field} state");
            assert_eq!(before[0].report, None, "corrupted {field} report");
            let lookup_id = if field == "id" {
                alternate_id.as_str()
            } else {
                appointment.as_str()
            };
            let error = service_status_for_store(
                &fixture.store,
                if field == "target" {
                    "other-target"
                } else {
                    "T"
                },
                "operator",
                Some(&RecordId::parse(lookup_id).unwrap()),
                None,
            )
            .unwrap_err();
            assert_eq!(
                error.code, "appointment_corrupt",
                "corrupted {field} binding"
            );
            assert_eq!(
                service_status_snapshot(&fixture.store),
                before,
                "read-only status changed the {field} row"
            );

            match field {
                "target" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET target='T' WHERE id=?1",
                            [appointment.as_str()],
                        )
                        .unwrap();
                }
                "noncanonical_body" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET body=?2 WHERE id=?1",
                            (appointment.as_str(), canonical_body.as_slice()),
                        )
                        .unwrap();
                }
                "revision" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET revision=?2 WHERE id=?1",
                            (appointment.as_str(), first_revision.as_str()),
                        )
                        .unwrap();
                }
                "epoch" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET epoch=?2 WHERE id=?1",
                            (appointment.as_str(), first_epoch.as_str()),
                        )
                        .unwrap();
                }
                "nonce" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET nonce=?2 WHERE id=?1",
                            (appointment.as_str(), nonce),
                        )
                        .unwrap();
                }
                "id" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET id=?2 WHERE id=?1",
                            (alternate_id.as_str(), appointment.as_str()),
                        )
                        .unwrap();
                }
                _ => unreachable!(),
            }
        }

        let completed_nonce = "corrupt-report-status-v1";
        let completed_appointment = insert_service_status_row(
            &mut fixture.store,
            "T",
            &first_revision,
            first_epoch.as_str(),
            completed_nonce,
            "completed",
        );
        let original_report = service_status_snapshot(&fixture.store)
            .into_iter()
            .find(|row| row.id == completed_appointment)
            .unwrap()
            .report
            .unwrap();
        let report_corruptions = [
            "invalid_json",
            "wrong_appointment",
            "wrong_target",
            "wrong_revision",
            "wrong_epoch",
            "wrong_state",
        ];
        for corruption in report_corruptions {
            match corruption {
                "invalid_json" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET report=?2 WHERE id=?1",
                            (completed_appointment.as_str(), b"{".as_slice()),
                        )
                        .unwrap();
                }
                "wrong_state" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET state='dispatching' WHERE id=?1",
                            [completed_appointment.as_str()],
                        )
                        .unwrap();
                }
                _ => {
                    let mut report: serde_json::Value =
                        serde_json::from_slice(&original_report).unwrap();
                    match corruption {
                        "wrong_appointment" => {
                            report["appointment"] = json!(format!("sha256:{}", "9".repeat(64)));
                        }
                        "wrong_target" => report["target"] = json!("other-target"),
                        "wrong_revision" => report["revision"] = json!(next_revision.id.as_str()),
                        "wrong_epoch" => {
                            report["epoch"] = json!(format!("sha256:{}", "7".repeat(64)));
                        }
                        _ => unreachable!(),
                    }
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET report=?2 WHERE id=?1",
                            (
                                completed_appointment.as_str(),
                                serde_json::to_vec(&report).unwrap(),
                            ),
                        )
                        .unwrap();
                }
            }
            let before = service_status_snapshot(&fixture.store);
            let error = service_status_for_store(
                &fixture.store,
                "T",
                "operator",
                None,
                Some(completed_nonce),
            )
            .unwrap_err();
            assert_eq!(
                error.code, "appointment_corrupt",
                "corrupted report {corruption}"
            );
            assert_eq!(service_status_snapshot(&fixture.store), before);
            match corruption {
                "wrong_state" => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET state='completed' WHERE id=?1",
                            [completed_appointment.as_str()],
                        )
                        .unwrap();
                }
                _ => {
                    fixture
                        .store
                        .connection()
                        .execute(
                            "UPDATE local_controller_services SET report=?2 WHERE id=?1",
                            (completed_appointment.as_str(), original_report.as_slice()),
                        )
                        .unwrap();
                }
            }
        }
    }
    #[test]
    fn verifier_prepare_refuses_oversized_literal_inventory_before_opening_state() {
        let directory = tempfile::tempdir().unwrap();
        let plan = directory.path().join("plan.json");
        std::fs::write(
            &plan,
            serde_json::to_vec(&verifier::VerifierPlan {
                image: format!("sha256:{}", "0".repeat(64)),
                command: crate::execution_snapshot::CommandSpec {
                    program: "/bin/sh".into(),
                    arguments: vec!["/artifact/app.sh".into()],
                    environment: Default::default(),
                },
                max_age_ms: 1000,
            })
            .unwrap(),
        )
        .unwrap();
        let inventory = directory.path().join("inventory.json");
        std::fs::write(&inventory, vec![b'x'; 4 * 1024 * 1024 + 1]).unwrap();
        let operation = OperationId::mint().unwrap().as_str().to_owned();
        let args = [
            "--harness-repo",
            "/no-such-harness",
            "--commit",
            "not-a-commit",
            "--inventory",
            inventory.to_str().unwrap(),
            "--operation",
            operation.as_str(),
            "--docker",
            "/no-such-docker",
            "--endpoint",
            "unix:///no-such-endpoint",
            "--file",
            plan.to_str().unwrap(),
        ];
        let failure = verifier_prepare(directory.path(), &args).unwrap_err();
        assert_eq!(failure.exit, exit_status::USAGE);
        assert_eq!(failure.message, "bounded regular operator file required");
    }
    #[test]
    fn native_gate_retention_cli_rejects_invalid_and_incomplete_arguments() {
        let root = tempfile::tempdir().unwrap();
        let too_many: Vec<&str> = (0..=MAX_ARGUMENTS / 2)
            .flat_map(|_| ["--target", "T"])
            .collect();
        for (args, expected) in [
            (
                &["unknown"][..],
                "native-gates requires list, status, or release",
            ),
            (&["list"][..], "--target is required"),
            (&["list", "--target", "T"][..], "--issuer is required"),
            (
                &["list", "--target", "T", "--issuer", "I", "--job", "bad"][..],
                "native-gates list does not take --job",
            ),
            (
                &["status", "--target", "T", "--issuer", "I"][..],
                "native-gates status and release require --job",
            ),
            (
                &["release", "--target", "T", "--issuer", "I", "--job", "bad"][..],
                "malformed record id \"bad\": expected sha256:<64 lowercase hex>",
            ),
        ] {
            let failure = native_gate_retention(root.path(), args).unwrap_err();
            assert_eq!(failure.exit, exit_status::USAGE, "args: {args:?}");
            assert_eq!(failure.message, expected, "args: {args:?}");
        }
        let mut oversized = vec!["list"];
        oversized.extend(too_many);
        let failure = native_gate_retention(root.path(), &oversized).unwrap_err();
        assert_eq!(failure.exit, exit_status::USAGE);
        assert_eq!(failure.message, "expected a finite set of flag/value pairs");
    }
    #[test]
    fn malformed_regular_target_input_and_symlinks_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        std::fs::write(&path, b"{\"unknown\":true}").unwrap();
        assert_eq!(
            read_spec(path.to_str().unwrap()).unwrap_err().exit,
            exit_status::USAGE
        );
        std::fs::write(&path, vec![b'x'; MAX_SPEC as usize + 1]).unwrap();
        assert_eq!(
            read_spec(path.to_str().unwrap()).unwrap_err().code,
            "file_too_large"
        );
        assert!(read_spec(dir.path().to_str().unwrap()).is_err());
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(read_spec(link.to_str().unwrap()).is_err());
            let fifo = dir.path().join("pipe");
            let output = std::process::Command::new("/usr/bin/mkfifo")
                .arg(&fifo)
                .output()
                .unwrap();
            assert!(output.status.success());
            assert!(read_spec(fifo.to_str().unwrap()).is_err());
        }
    }
    #[test]
    fn whitespace_operator_labels_cannot_initialize_native_authority() {
        let mut f = Fixture::new();
        let snapshot = inspect_at(f.store.project_dir().into(), f.store.project()).unwrap();
        for (name, issuer) in [("   ", "issuer"), ("T", "   ")] {
            assert!(matches!(
                target::acquire_controller(&mut f.store, name, issuer),
                Err(target::TargetError::Invalid(_))
            ));
            assert_eq!(
                authority::inspect(&snapshot).unwrap().state,
                "unbound",
                "invalid labels must not initialize authority"
            );
            let rows: i64 = f
                .store
                .read_connection()
                .query_row("SELECT count(*) FROM local_targets", [], |r| r.get(0))
                .unwrap();
            assert_eq!(rows, 0);
            assert!(
                Flags::parse(
                    &["--target", name, "--issuer", issuer],
                    &["--target", "--issuer"],
                    &[]
                )
                .is_err()
            );
        }
    }
    #[test]
    fn unknown_owner_does_not_appoint_or_initialize_authority() {
        let mut f = Fixture::new();
        let snapshot = inspect_at(f.store.project_dir().into(), f.store.project()).unwrap();
        assert_eq!(authority::inspect(&snapshot).unwrap().state, "unbound");
        let before: i64 = f
            .store
            .read_connection()
            .query_row("SELECT count(*) FROM local_targets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            existing_owner(&mut f.store, "unknown", "issuer")
                .unwrap_err()
                .code,
            "target_missing"
        );
        let after: i64 = f
            .store
            .read_connection()
            .query_row("SELECT count(*) FROM local_targets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after);
        assert_eq!(authority::inspect(&snapshot).unwrap().state, "unbound");
    }
    #[test]
    fn proposal_preflight_rejects_malformed_and_unretained_subjects_without_appointment() {
        let f = Fixture::new();
        let snapshot = inspect_at(f.store.project_dir().into(), f.store.project()).unwrap();
        let mut spec = f.spec();
        spec.objective_authorization = "invalid".into();
        assert!(target::validate_proposal(&f.store, spec).is_err());
        let mut spec = f.spec();
        spec.baseline = format!("sha256:{}", "1".repeat(64));
        assert!(target::validate_proposal(&f.store, spec).is_err());
        let count: i64 = f
            .store
            .read_connection()
            .query_row("SELECT count(*) FROM local_targets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
        assert_eq!(authority::inspect(&snapshot).unwrap().state, "unbound");
        assert!(target::validate_proposal(&f.store, f.spec()).is_ok());
        assert_eq!(authority::inspect(&snapshot).unwrap().state, "unbound");
    }
    #[test]
    fn existing_owner_checks_issuer_before_acquisition_and_respects_live_lock() {
        let mut f = Fixture::new();
        let owner = target::acquire_controller(&mut f.store, "T", "issuer").unwrap();
        let before = authority::status(&f.store).unwrap();
        assert_eq!(
            existing_owner(&mut f.store, "T", "wrong").unwrap_err().code,
            "issuer_mismatch"
        );
        assert_eq!(
            existing_owner(&mut f.store, "T", "issuer")
                .unwrap_err()
                .code,
            "controller_busy"
        );
        assert_eq!(authority::status(&f.store).unwrap(), before);
        drop(owner);
        assert!(existing_owner(&mut f.store, "T", "issuer").is_ok());
    }
    #[test]
    fn bounded_authority_inspection_exposes_epoch_without_changing_files() {
        let mut f = Fixture::new();
        let owner = target::acquire_controller(&mut f.store, "T", "issuer").unwrap();
        let snapshot = inspect_at(f.store.project_dir().into(), f.store.project()).unwrap();
        let database = f.store.project_dir().join("state.db");
        let before = std::fs::read(&database).unwrap();
        let witness = authority::status(&f.store).unwrap();
        let observed = authority::inspect(&snapshot).unwrap();
        assert_eq!(observed.state, "active");
        assert!(observed.binding_matches);
        assert_eq!(observed.witness.as_ref().unwrap(), &witness);
        assert_eq!(std::fs::read(&database).unwrap(), before);
        assert_eq!(authority::status(&f.store).unwrap(), witness);
        f.store
            .connection()
            .execute(
                "UPDATE local_authority_state SET epoch=?1",
                [format!("sha256:{}", "1".repeat(64))],
            )
            .unwrap();
        let drift = authority::inspect(&snapshot).unwrap();
        assert_eq!(drift.state, "drift");
        assert!(!drift.binding_matches);
        f.store
            .connection()
            .execute(
                "UPDATE local_authority_state SET epoch=?1",
                [owner.authority_epoch().as_str()],
            )
            .unwrap();
        let frozen = authority::freeze(
            &mut f.store,
            &observed.witness.unwrap().epoch,
            "operator stop",
        )
        .unwrap();
        assert_eq!(authority::inspect(&snapshot).unwrap().state, "frozen");
        assert!(matches!(
            authority::freeze(&mut f.store, owner.authority_epoch(), "stale"),
            Err(authority::AuthorityError::Stale)
        ));
        assert_eq!(authority::status(&f.store).unwrap(), frozen);
    }
    #[cfg(unix)]
    #[test]
    fn retained_handoff_projection_preserves_request_without_agent_authority() {
        // This package fixture models trusted verifier evidence; its projection
        // is not a live provider or native verifier qualification result.
        let mut f = crate::local_generation::tests::Fixture::new();
        let generation = f.prepare("cli-observation").unwrap();
        let agent = handoff::appoint(&mut f.v.f.store, &f.v.owner, "cli-observer").unwrap();
        let grant = crate::local_acceptance::qualify(
            &mut f.v.f.store,
            &f.v.owner,
            &mut f.broker,
            &f.carrier,
            &f.binding,
            &f.v.execution,
            &f.v.artifact,
            &f.v.permit,
            &f.evidence,
        )
        .unwrap();
        let expiry = grant.expires_ms().min(crate::clock::epoch_ms() + 120_000);
        let request = handoff::prepare(
            &mut f.v.f.store,
            &f.v.owner,
            &agent,
            &mut f.broker,
            &f.carrier,
            &grant,
            generation.id(),
            "cli-inspection",
            expiry,
        )
        .unwrap();
        drop(grant);
        let retained = handoff::show(&f.v.f.store, request.id()).unwrap();
        let exact = serde_json::to_value(&retained.request).unwrap();
        let (json, text) = handoff_observation(retained);
        assert_eq!(json["id"], request.id().as_str());
        assert_eq!(json["state"], "prepared");
        assert_eq!(json["request"], exact);
        assert!(json["receipt"].is_null());
        assert_eq!(json["historical_only"], true);
        assert_eq!(
            json["grants_agent_authority"], false,
            "retained inspection cannot grant current agent authority"
        );
        assert!(text.contains("no current agent authority"));
        assert_eq!(
            handoff::show(&f.v.f.store, request.id()).unwrap().state,
            "prepared"
        );
    }
}
