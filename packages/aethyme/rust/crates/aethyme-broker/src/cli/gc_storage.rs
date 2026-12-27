//! `broker gc`, `storage` and `reclaim`: disk the broker can give back.

use super::*;

mod artifact_reconcile_all_removal;
mod artifact_reconcile_removal;
mod artifact_reconcile_view;
mod gc_apply_view;
mod gc_plan_view;
mod gc_run_removal;
mod lane_removal;
mod reclaim_action;
mod reclaim_apply_metric;
mod reclaim_budgets;
mod reclaim_durations;
mod reclaim_plan_metric;
mod reclaim_run_removal;
mod reclaim_sizing;
mod remote_branch_removal;
mod shared_plan;
mod storage_apply_view;
mod storage_command;
mod storage_identity_command;
mod storage_lock_command;
mod storage_plan_view;
mod sweep_service;
mod sweep_view;
mod sweep_worker_removal;
mod trash_drain_removal;
mod worker_environment;

use artifact_reconcile_all_removal::artifact_use_refusal_message;
use artifact_reconcile_all_removal::run_gc_artifact_use_reconcile_all;
use artifact_reconcile_removal::run_gc_artifact_use_reconcile;
use artifact_reconcile_view::render_artifact_use_reconcile_plan;
use artifact_reconcile_view::render_artifact_use_reconcile_report;
pub(super) use gc_apply_view::render_gc_apply;
pub(super) use gc_plan_view::render_gc_plan;
pub(super) use gc_run_removal::run_gc;
use lane_removal::GC_TRASH_DRAIN_LANE_BUSY;
use lane_removal::run_checkout_retirement_lane_process;
use lane_removal::run_trash_catchup_lane_process;
pub(super) use reclaim_action::ReclaimAction;
pub(super) use reclaim_action::parse_reclaim_action;
use reclaim_apply_metric::ReclaimApplyMetric;
use reclaim_budgets::reclaim_discovery_budget;
use reclaim_budgets::reclaim_sizing_budget;
#[cfg(test)]
use reclaim_budgets::shortened_budget;
use reclaim_durations::duration_ms;
use reclaim_durations::elapsed_ms;
use reclaim_plan_metric::ReclaimPlanPhases;
use reclaim_plan_metric::ReclaimPlanView;
use reclaim_plan_metric::reclaim_plan_metric_details;
use reclaim_plan_metric::reclaim_plan_notes;
pub(super) use reclaim_run_removal::run_reclaim;
use reclaim_sizing::SizingPhases;
use reclaim_sizing::count_reclaimable;
use reclaim_sizing::size_whole_root_plan;
use remote_branch_removal::render_remote_branch_cleanup;
use remote_branch_removal::run_gc_remote_branches;
#[cfg(unix)]
use shared_plan::run_shared_gc_plan;
#[cfg(not(unix))]
use shared_plan::run_shared_gc_plan;
pub(super) use storage_apply_view::render_storage_apply;
pub(super) use storage_apply_view::render_storage_attribution;
pub(super) use storage_command::run_storage;
use storage_identity_command::run_storage_identity;
use storage_lock_command::run_storage_maintenance_lock;
pub(super) use storage_plan_view::render_storage_plan;
#[cfg(target_os = "macos")]
use sweep_service::preflight_managed_gc_tick;
#[cfg(target_os = "macos")]
use sweep_service::run_gc_sweep_service;
#[cfg(not(target_os = "macos"))]
use sweep_service::run_gc_sweep_service;
#[cfg(test)]
pub(super) use sweep_service::service_confirmation;
use sweep_view::render_gc_sweep;
#[cfg(test)]
use sweep_worker_removal::enter_worker_run_scopes;
use sweep_worker_removal::run_artifact_sweep_continuation_worker;
use sweep_worker_removal::validate_artifact_sweep_worker_invocation;
#[cfg(test)]
use trash_drain_removal::gc_trash_drain;
use trash_drain_removal::run_gc_trash;
#[cfg(test)]
use worker_environment::ARTIFACT_WORKER_TEST_ENVIRONMENT_KEYS;
#[cfg(test)]
use worker_environment::artifact_worker_environment_has;
use worker_environment::artifact_worker_test_or_build_environment;

/// Default number of items any one plan list prints before summarising.
pub(super) const GC_LIST_CAP: usize = 5;

#[cfg(test)]
mod artifact_use_refusal_tests {
    use super::artifact_use_refusal_message;
    use crate::auto_cleanup::ClosedArtifactCheckoutCohortUnavailableReason as Reason;

    #[test]
    fn every_refusal_keeps_its_code_and_says_retaining_is_safe() {
        for (reason, expected) in [
            (Reason::IndexIncomplete, "Plan again later"),
            (Reason::SpawnedWitnessMismatch, "Planning again will not"),
            (Reason::SpawnedOwnerMissing, "adopted session"),
            (Reason::CheckoutMissing, "no longer exists"),
            (Reason::AliasOverlapOutsideCohort, "overlaps"),
            (Reason::NonClosedAlias, "still open"),
            (Reason::SessionChanged, "gc plan --json"),
        ] {
            let message = artifact_use_refusal_message(reason, 7, false, false);
            assert!(
                message.starts_with(&format!(
                    "artifact-use reconciliation refused: {}; no markers were changed.",
                    reason.code()
                )),
                "{message}"
            );
            assert!(message.contains(expected), "{message}");
            assert!(message.contains("retained is safe"), "{message}");
            assert!(
                message.contains("Do not remove markers manually"),
                "{message}"
            );
        }
    }

    #[test]
    fn a_changed_session_says_whether_it_is_open_or_already_cleaned() {
        let open = artifact_use_refusal_message(Reason::SessionChanged, 7, true, false);
        assert!(open.contains("Session 7 is still open"), "{open}");
        let cleaned = artifact_use_refusal_message(Reason::SessionChanged, 7, false, true);
        assert!(
            cleaned.contains("Session 7 has already been cleaned"),
            "{cleaned}"
        );
    }
}

#[cfg(test)]
mod reclaim_plan_tests {
    use super::*;
    use crate::reclaim::{InFlightClaim, InFlightPlan, claim_in_flight, classify, record_sizes};
    use std::time::Duration;

    #[test]
    fn a_budget_override_only_ever_shortens() {
        let default = Duration::from_secs(60);
        assert_eq!(shortened_budget(default, None), default);
        assert_eq!(shortened_budget(default, Some("0")), Duration::ZERO);
        assert_eq!(
            shortened_budget(default, Some(" 1500 ")),
            Duration::from_millis(1500)
        );
        assert_eq!(shortened_budget(default, Some("600000")), default);
        assert_eq!(shortened_budget(default, Some("-1")), default);
        assert_eq!(shortened_budget(default, Some("soon")), default);
    }

    /// One reclaimable candidate holding a 32-byte file, and a marker naming
    /// this live process as another whole-root plan in flight.
    fn root_with_a_live_holder() -> (
        tempfile::TempDir,
        Vec<crate::ReclaimCandidate>,
        InFlightPlan,
        crate::reclaim::InFlightGuard,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("idle/target")).unwrap();
        std::fs::write(root.join("idle/target/x"), [b'x'; 32]).unwrap();
        let candidates = vec![classify(
            &root.join("idle/target"),
            &root.join("idle"),
            0,
            &[],
        )];
        let holder = InFlightPlan::current(now_ms());
        let guard = match claim_in_flight(root, holder.clone(), &|_| true).unwrap() {
            InFlightClaim::Claimed(guard) => guard,
            InFlightClaim::HeldBy(other) => panic!("fresh root already held by {other:?}"),
        };
        (tmp, candidates, holder, guard)
    }

    /// `--full-scan` used to wait 20 s for a budgeted holder and then list
    /// everything unmeasured. Unbounded, it must measure at once: with a
    /// live holder and no deadline, any wait would never end.
    #[test]
    fn a_full_scan_never_defers_to_a_plan_in_flight() {
        let (tmp, mut candidates, holder, _guard) = root_with_a_live_holder();

        let (report, phases) = size_whole_root_plan(
            tmp.path(),
            &mut candidates,
            Some(InFlightClaim::HeldBy(holder)),
            None,
        );

        assert_eq!(report.deferred_to, None);
        assert_eq!((report.measured, report.unmeasured), (1, 0));
        assert_eq!(report.budget_ms, None);
        assert_eq!(candidates[0].bytes, Some(32));
        assert_eq!(phases.size_shares, 1, "a full scan shares what it measured");
    }

    /// A budgeted plan that finds a holder waits only within its one sizing
    /// deadline, then reuses whatever the holder has shared so far.
    #[test]
    fn a_budgeted_plan_reuses_what_a_running_holder_has_shared() {
        let (tmp, mut candidates, holder, _guard) = root_with_a_live_holder();
        let shared = [(tmp.path().join("idle/target"), 7_u64)];
        record_sizes(
            tmp.path(),
            now_ms(),
            crate::reclaim::SIZE_REUSE_WINDOW_MS,
            &shared,
        )
        .unwrap();

        let (report, _) = size_whole_root_plan(
            tmp.path(),
            &mut candidates,
            Some(InFlightClaim::HeldBy(holder.clone())),
            Some(Duration::ZERO),
        );

        assert_eq!(report.deferred_to, Some(holder));
        assert_eq!((report.reused, report.measured), (1, 0));
        assert_eq!(candidates[0].bytes, Some(7));
        assert_eq!(report.budget_ms, Some(0));
    }

    /// The `reclaim.apply` row counts kept candidates by protection, never
    /// by their free-text reasons, which can name paths and processes.
    #[test]
    fn the_apply_metric_counts_kept_candidates_by_protection_only() {
        let root = std::path::Path::new("/r");
        let active = classify(
            &root.join("a/target"),
            &root.join("a"),
            0,
            &[root.join("a")],
        );
        let idle = classify(&root.join("b/target"), &root.join("b"), 0, &[]);
        let metric = ReclaimApplyMetric {
            session_scoped: false,
            exact_match: false,
            scan_ms: 1,
            protection_ms: 2,
            review_ms: 3,
            removal_ms: 0,
            candidates_scanned: 2,
            reviewed_reclaimable: 1,
            withdrawn: 0,
        };

        let row = metric.details(&[active, idle], None, Some("review_unavailable"));

        assert_eq!(row["phase_counts"]["kept_active_session"], 1);
        assert_eq!(row["phase_counts"]["authorized"], 1);
        assert_eq!(row["phase_counts"]["removed"], 0);
        assert_eq!(row["reclaim_apply"]["refused"], "review_unavailable");
        assert_eq!(row["reclaim_apply"]["review"], "saved_review");
        assert_eq!(row["phase_timings_ms"]["review"], 3);
        assert!(!row.to_string().contains("/r/"), "{row}");
    }
}

#[cfg(test)]
mod artifact_worker_tests {
    use super::*;

    fn worker_environment_fixture() -> (tempfile::TempDir, crate::test_storage::TestStorage, Broker)
    {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().canonicalize().unwrap();
        std::fs::write(root.join("README.md"), "worker environment fixture\n").unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "README.md"],
            vec![
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&root).unwrap();
        (owner, storage, broker)
    }

    /// The lane process's body records `checkout_trash_catchup` (with the
    /// I/O policy) into the command's recorder, which the command metric
    /// row is built from; the hidden action is refused outside the worker.
    #[test]
    fn the_trash_catchup_lane_records_its_attachment_and_is_refused_in_tests() {
        let (owner, _storage, broker) = worker_environment_fixture();
        let host = owner.path().join("host-state");
        std::fs::create_dir_all(&host).unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.run_checkout_trash_catchup_process(
                Some(&host),
                Some(crate::clock::epoch_ms()),
                "important",
                crate::checkout_trash::HostPressure::default,
            );
        }
        let attachments = recorder.attachments();
        let lane = attachments
            .get("checkout_trash_catchup")
            .expect("the lane attaches its record");
        assert_eq!(lane["io_policy"], "important", "{lane}");
        assert_eq!(lane["end_reason"], "caught_up", "{lane}");
        // The hidden action runs the worker entry's invocation checks: in a
        // test (or build) environment it is refused before anything opens.
        assert!(
            validate_artifact_sweep_worker_invocation(
                Some("1"),
                false,
                2,
                artifact_worker_test_or_build_environment(),
            )
            .is_err()
        );
    }

    /// `gc trash drain` refuses, removing nothing, while another catch-up
    /// lane holds the host lock, and runs once it is free. An empty trash
    /// is caught up whoever holds the lock.
    #[test]
    fn gc_trash_drain_refuses_while_another_lane_is_live() {
        let (owner, _storage, broker) = worker_environment_fixture();
        let host = owner.path().join("host-state");
        std::fs::create_dir_all(&host).unwrap();
        let lane = crate::checkout_trash::try_deleter_lock(
            &host.join(crate::broker::TRASH_CATCHUP_LOCK_FILE),
        )
        .unwrap()
        .unwrap();
        let no_pressure = crate::checkout_trash::HostPressure::default;
        let empty = gc_trash_drain(
            &broker,
            Some(&host),
            std::time::Duration::from_secs(60),
            no_pressure,
        )
        .unwrap();
        assert_eq!(empty["end_reason"], "caught_up", "{empty}");
        let gone = owner.path().join("pool/.aethyme-checkout-trash");
        broker
            .record_checkout_trash_row_cause(
                &gone,
                &format!("{}-1-1-0", crate::clock::epoch_ms()),
                serde_json::from_value(
                    serde_json::json!({"device": 1, "inode": 1, "session_id": 1}),
                )
                .unwrap(),
            )
            .unwrap();
        let refused = gc_trash_drain(
            &broker,
            Some(&host),
            std::time::Duration::from_secs(60),
            no_pressure,
        );
        match refused {
            Err(UsageError::Message(message)) => {
                assert_eq!(message, GC_TRASH_DRAIN_LANE_BUSY);
            }
            other => panic!("expected the lane-busy refusal, got {other:?}"),
        }
        drop(lane);
        // The first free run drops the row, whose entry never existed.
        for end_reason in ["no_progress", "caught_up"] {
            let ran = gc_trash_drain(
                &broker,
                Some(&host),
                std::time::Duration::from_secs(60),
                no_pressure,
            )
            .unwrap();
            assert_eq!(ran["end_reason"], end_reason, "{ran}");
            assert_eq!(ran["entries_remaining"], 0, "{ran}");
        }
        assert!(
            gc_trash_drain(
                &broker,
                None,
                std::time::Duration::from_secs(60),
                no_pressure
            )
            .is_err()
        );
    }

    /// The worker entry point resolves the `[cleanup]` source before the
    /// pacing reads it, and the worker run records it for `broker status`.
    #[test]
    fn the_worker_run_resolves_and_records_its_cleanup_config_source() {
        let (_owner, _storage, mut broker) = worker_environment_fixture();
        let root = broker.main_root().to_path_buf();
        {
            let _scopes = enter_worker_run_scopes(&root, crate::gc::BackgroundPriority::default());
            assert!(crate::cleanup_config::installed_for(&root).is_some());
            let _ = broker.run_artifact_sweep_recovery_worker(|| {});
        }
        assert!(crate::cleanup_config::installed_for(&root).is_none());
        let recorded = broker
            .store_ref()
            .meta_get(crate::cleanup_config::SUMMARY_KEY)
            .unwrap()
            .expect("the worker run records its [cleanup] source");
        assert!(recorded.contains("no_default_branch"), "{recorded}");
    }

    #[test]
    fn produced_worker_environment_passes_consumer_without_test_database_override() {
        let (_owner, _storage, mut broker) = worker_environment_fixture();
        let root = broker.main_root().to_path_buf();
        let database = broker.store().db_path().to_path_buf();
        let gate_scope = crate::gate_database::for_child(&root, &database, None).unwrap();
        for scope in [None, Some(std::ffi::OsStr::new(&gate_scope))] {
            let command = broker
                .artifact_sweep_worker_command(std::path::Path::new("unused-router"), &root, scope)
                .unwrap();
            let environment: std::collections::BTreeMap<_, _> = command
                .get_envs()
                .map(|(key, value)| (key.to_os_string(), value.map(std::ffi::OsStr::to_os_string)))
                .collect();
            assert_eq!(
                environment.get(std::ffi::OsStr::new(crate::BROKER_DB_ENV)),
                Some(&None)
            );
            assert!(
                environment
                    .get(std::ffi::OsStr::new("AETHYME_BROKER_STORAGE_CONTEXT_V1"))
                    .is_some_and(Option::is_some)
            );
            assert_eq!(
                environment
                    .get(std::ffi::OsStr::new(crate::gc::ARTIFACT_SWEEP_WORKER_ENV))
                    .and_then(Option::as_deref),
                Some(std::ffi::OsStr::new("1"))
            );
            assert_eq!(
                environment.get(std::ffi::OsStr::new(crate::gate_database::SCOPE_ENV)),
                Some(&scope.map(std::ffi::OsStr::to_os_string)),
                "the emitted scope must be the exact snapshot used for the database proof"
            );
            let forbidden = artifact_worker_environment_has(|key| {
                environment
                    .get(std::ffi::OsStr::new(key))
                    .is_some_and(Option::is_some)
            });
            assert!(
                validate_artifact_sweep_worker_invocation(Some("1"), false, 2, forbidden).is_ok()
            );
            assert_eq!(
                crate::gate_database::resolve(&root, None, scope).unwrap(),
                database,
                "removing the pin must preserve the exact database the child opens"
            );
            // Test the produced environment through the real consumer predicate
            // without inheriting the Cargo runner's own ambient test markers.
            for marker in ARTIFACT_WORKER_TEST_ENVIRONMENT_KEYS {
                assert!(
                    validate_artifact_sweep_worker_invocation(
                        Some("1"),
                        false,
                        2,
                        artifact_worker_environment_has(|key| key == *marker
                            || environment
                                .get(std::ffi::OsStr::new(key))
                                .is_some_and(Option::is_some)),
                    )
                    .is_err(),
                    "test marker {marker} must still refuse"
                );
            }
        }
    }

    #[test]
    fn worker_command_refuses_database_resolution_mismatch_or_invalid_gate_scope() {
        let (_owner, storage, mut broker) = worker_environment_fixture();
        let root = broker.main_root().to_path_buf();
        let other_database = storage.root().join("different-worker.db");
        let different_scope =
            crate::gate_database::for_child(&root, &other_database, None).unwrap();
        for scope in [
            std::ffi::OsStr::new(&different_scope),
            std::ffi::OsStr::new("malformed-scope"),
        ] {
            assert!(
                broker
                    .artifact_sweep_worker_command(
                        std::path::Path::new("unused-router"),
                        &root,
                        Some(scope)
                    )
                    .is_err()
            );
        }
        let other_root = tempfile::tempdir().unwrap();
        assert!(
            broker
                .artifact_sweep_worker_command(
                    std::path::Path::new("unused-router"),
                    other_root.path(),
                    None
                )
                .is_err()
        );
        assert!(broker.store().db_path().is_file());
    }

    #[test]
    fn hidden_worker_cli_rejects_untrusted_invocations_before_repository_open() {
        assert!(validate_artifact_sweep_worker_invocation(None, false, 2, false).is_err());
        assert!(validate_artifact_sweep_worker_invocation(Some("wrong"), false, 2, false).is_err());
        assert!(validate_artifact_sweep_worker_invocation(Some("1"), true, 2, false).is_err());
        assert!(validate_artifact_sweep_worker_invocation(Some("1"), false, 1, false).is_err());
        assert!(validate_artifact_sweep_worker_invocation(Some("1"), false, 2, true).is_err());
        assert!(validate_artifact_sweep_worker_invocation(Some("1"), false, 2, false).is_ok());
        assert!(artifact_worker_environment_has(
            |key| key == crate::BROKER_DB_ENV
        ));
        assert!(artifact_worker_environment_has(
            |key| key == "AETHYME_TEST_DB_SUFFIX"
        ));
        assert!(!artifact_worker_environment_has(|_| false));
    }
}
