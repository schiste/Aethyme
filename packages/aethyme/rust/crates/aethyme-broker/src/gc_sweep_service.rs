//! Opt-in, per-repository macOS scheduling for the public fixed GC sweep.
//!
//! The service plan binds the immutable router and engine pair selected by the
//! managed installer. The LaunchAgent only invokes the public `gc sweep`
//! command; native GC policy, admission, singleton and retry state stay in the
//! broker.

use crate::scheduled_service::{
    absolute_directory, binary_digest, digest, executable, invalid, text, xml,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod binding_records;
mod bounded_receipts;
mod claim_checks;
#[cfg(target_os = "macos")]
mod control;
#[cfg(target_os = "macos")]
mod control_home;
mod control_steps;
mod dead_record;
mod dead_record_removal;
mod install;
mod load_retry;
#[cfg(target_os = "macos")]
mod managed_tick;
mod plan_build;
mod plan_checks;
mod receipt_read;
mod receipt_types;
mod receipt_write;
mod reclaim_advice;
mod record_archive_removal;
mod record_read;
mod record_types;
mod refresh_outcome;
mod refresh_reload;
mod refresh_restore_removal;
mod refresh_steps;
mod repair_advice;
mod repair_types;
mod runtime_binding;
mod runtime_pair;
mod scheduled_refresh;
mod scheduled_types;
mod schemas;
mod service_check;
mod service_paths;
#[cfg(target_os = "macos")]
mod status_advice;
mod status_check;
mod tick_advice;
mod tick_describe;
#[cfg(target_os = "macos")]
mod tick_preflight;
mod tick_probe;
mod tick_records;
mod tick_types;
mod tick_verdict;
mod trash_drain;
mod uninstall_removal;
mod unit_template;
mod update_refresh;
mod update_refresh_steps;

use binding_records::{
    record_binding, record_unit_template_outdated, running_is_current_selection, tick_refusing,
};
use bounded_receipts::{read_bounded_json, write_bounded_receipt, write_refresh_receipt};
#[cfg(target_os = "macos")]
use claim_checks::RECLAIM_WAIT;
use claim_checks::{record_open_failure_with, reverify_claim};
#[cfg(target_os = "macos")]
pub(crate) use control::control;
#[cfg(target_os = "macos")]
pub(crate) use control_home::{control_home, uuid_for_current_repository};
#[cfg(any(test, target_os = "macos"))]
use control_steps::control_with;
use control_steps::observation_name;
#[cfg(any(test, target_os = "macos"))]
use dead_record::control_dead_record;
use dead_record::install_replacing_dead_record;
#[cfg(target_os = "macos")]
pub(crate) use dead_record_removal::existing_installation_for;
#[cfg(test)]
use dead_record_removal::existing_installation_with;
use dead_record_removal::uninstall_dead_record;
pub(crate) use install::install;
#[cfg(test)]
use install::install_exact_plan_files;
use install::{matches_fresh_generation, now_unix_ms};
#[cfg(any(test, target_os = "macos"))]
use load_retry::retry_unconfirmed_load_with;
#[cfg(target_os = "macos")]
pub(crate) use managed_tick::ManagedTick;
use plan_build::generation;
#[cfg(test)]
use plan_checks::validate_plan;
use plan_checks::{load, valid_hex_digest, verify_runtime};
use receipt_read::{read_control, read_last_pass, read_receipt_bytes, write_control};
use receipt_types::{ControlReceipt, LastPassReceipt};
pub(crate) use receipt_types::{Plan, RuntimePair};
use receipt_write::{bounded_error, write_last_pass};
#[cfg(test)]
pub(crate) use reclaim_advice::reclaim_advice;
use reclaim_advice::reclaim_advice_for_plan;
#[cfg(test)]
use record_archive_removal::move_file_with;
use record_archive_removal::{archive_record, move_file};
use record_read::label_state_name;
pub(crate) use record_read::read_record;
pub(crate) use record_types::InstallationRecord;
use record_types::{RECORD_ARCHIVE_DIRECTORY, RECORD_ARCHIVES_KEPT};
pub(crate) use refresh_outcome::RefreshOutcome;
use refresh_outcome::refresh_record_with;
use refresh_reload::{interrupted_refresh_archive, reload_refreshed};
use refresh_restore_removal::restore_record;
#[cfg(test)]
use refresh_steps::publish_or_restore;
use refresh_steps::refresh_steps;
#[cfg(test)]
use repair_advice::repair_advice;
use repair_advice::repair_advice_for;
pub(crate) use repair_types::RepairAdvice;
use repair_types::{
    activate_command, last_acknowledged_scheduler_state, load_unconfirmed, status_next_action,
};
use runtime_binding::{RuntimeBinding, current_selection, runtime_binding};
pub(crate) use runtime_pair::runtime_pair;
use scheduled_refresh::schedule_refresh_with;
#[cfg(test)]
use scheduled_types::SCHEDULED_REFRESH_MAX_BACKOFF_MS;
pub(crate) use scheduled_types::ScheduledRefresh;
use scheduled_types::{
    SCHEDULED_REFRESH_RECEIPT, SCHEDULED_REFRESH_SCHEMA, current_bundle,
    scheduled_refresh_backoff_ms,
};
pub(crate) use schemas::REFRESH_COMMAND;
use schemas::SERVICE_ENV_GENERATION;
use schemas::SERVICE_ENV_UUID;
#[cfg(test)]
use schemas::SERVICE_PATH;
use schemas::{
    CONTROL_SCHEMA, ERROR_SCHEMA, MAX_RECEIPT_BYTES, PLAN_SCHEMA, RECEIPT_SCHEMA, REFRESH_SCHEMA,
    SERVICE_DIRECTORY, SERVICE_INTERVAL_SECONDS, STARTED_SCHEMA, TICK_BLOCKED_AFTER_MS,
    TICK_STARTED_RECEIPT, UNIT_DIRECTORY, VERSION_PROBE_BUDGET, VERSION_PROBE_BYTES,
};
pub(crate) use service_check::ServiceCheck;
#[cfg(target_os = "macos")]
use service_paths::current_repository;
use service_paths::expected_directory;
pub(crate) use service_paths::service_plan;
#[cfg(target_os = "macos")]
pub(crate) use status_advice::{SWEEP_RECENT_WINDOW_MS, status_service_advice, sweeping_within};
#[cfg(any(test, target_os = "macos"))]
pub(crate) use status_check::status_service_check;
#[cfg(any(test, target_os = "macos"))]
use tick_advice::automatic_refresh_proof;
use tick_advice::{blocked_tick_advice, signal_probe};
use tick_describe::tick_unanswered;
#[cfg(target_os = "macos")]
use tick_preflight::launchctl;
#[cfg(target_os = "macos")]
pub(crate) use tick_preflight::{
    managed_tick_requested, preflight_managed_tick, record_managed_tick,
};
use tick_probe::{tick_process, unanswered_tick};
use tick_records::write_tick_failure;
#[cfg(test)]
use tick_records::write_tick_started;
#[cfg(target_os = "macos")]
pub(crate) use tick_records::{record_tick_failure, record_tick_started};
use tick_types::{SignalAnswer, TickProcess, UnansweredTick, tick_timestamps};
use tick_verdict::{
    TICK_BLOCKED_ACTION, TICK_BLOCKED_CAUSE, TICK_ENDED_CAUSE, TICK_UNVERIFIED_ACTION,
    TICK_UNVERIFIED_CAUSE, decide_tick_process,
};
use trash_drain::{
    UNRECLAIMED_PASSES_ADVICE_THRESHOLD, pass_reclaimed, reclaimed_nothing_because,
    trash_drain_since,
};
use uninstall_removal::uninstall_loaded;
#[cfg(test)]
use unit_template::{UnitTemplate, render_unit_with};
use unit_template::{render_unit, unit_template, unit_template_outdated};
pub(crate) use update_refresh::UpdateRefresh;
#[cfg(target_os = "macos")]
pub(crate) use update_refresh::refresh_for_update;
#[cfg(test)]
use update_refresh::refresh_for_update_with;
#[cfg(test)]
use update_refresh_steps::needs_update_refresh;
#[cfg(target_os = "macos")]
pub(crate) use update_refresh_steps::refresh_current;
use update_refresh_steps::refresh_for_update_within;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduled_service::launchd::Observation;
    use std::os::unix::fs::PermissionsExt;

    fn fixture() -> (tempfile::TempDir, Plan) {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let repo = temp.path().join("repo");
        let version_directory = temp
            .path()
            .join("install/.aethyme-managed/versions/v0.8.50-test");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&version_directory).unwrap();
        let router = version_directory.join("aethyme");
        let engine = version_directory.join("aethyme-engine-cli");
        fs::write(&router, b"router fixture").unwrap();
        fs::write(&engine, b"engine fixture").unwrap();
        fs::set_permissions(&router, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o700)).unwrap();
        let managed_root = temp.path().join("install/.aethyme-managed");
        let runtime = RuntimePair {
            managed_root,
            version_directory,
            runtime_version: "0.8.50".into(),
            runtime_build_identity: "0.8.50 (build_revision=fixture)".into(),
            router: router.clone(),
            engine: engine.clone(),
            router_sha256: binary_digest(&router).unwrap(),
            engine_sha256: binary_digest(&engine).unwrap(),
        };
        let plan = Plan::from_runtime(
            &repo,
            "123e4567-e89b-42d3-a456-426614174000",
            &home,
            // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
            unsafe { libc::geteuid() },
            &runtime,
        )
        .unwrap();
        (temp, plan)
    }

    fn install_fixture(plan: &Plan) {
        install_exact_plan_files(plan).unwrap();
    }

    #[test]
    fn the_sweep_runs_with_a_path_that_reaches_homebrew_jj() {
        // launchd's default search path has no Homebrew directory, so a
        // unit without its own PATH could not start `jj`, and every jj
        // cleanup lane failed with ENOENT when the scheduled sweep ran.
        let (_temp, plan) = fixture();
        let path = plan
            .unit
            .split("<key>PATH</key><string>")
            .nth(1)
            .and_then(|rest| rest.split("</string>").next())
            .expect("the unit sets PATH");
        let directories: Vec<&str> = path.split(':').collect();
        for required in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
            assert!(
                directories.contains(&required),
                "{required} missing from {path}"
            );
        }
    }

    #[test]
    fn plan_digest_binds_both_binaries_and_fixed_public_tick() {
        let (_temp, plan) = fixture();
        assert_eq!(plan.interval_seconds, 900);
        assert!(plan.unit.contains("<string>broker</string><string>gc</string><string>sweep</string><string>--json</string>"));
        assert!(plan.unit.contains("<key>RunAtLoad</key><false/>"));
        assert!(
            plan.unit
                .contains("<key>AETHYME_GC_SWEEP_SERVICE_GENERATION</key>")
        );
        assert_eq!(plan.router_sha256.len(), 64);
        assert_eq!(plan.engine_sha256.len(), 64);
        let encoded = serde_json::to_vec(&plan).unwrap();
        validate_plan(&plan, &encoded, &plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let mut changed = plan.clone();
        let replacement = if changed.engine_sha256.starts_with('0') {
            "1"
        } else {
            "0"
        };
        changed.engine_sha256.replace_range(0..1, replacement);
        assert!(
            validate_plan(
                &changed,
                &serde_json::to_vec(&changed).unwrap(),
                &plan.home,
                &plan.repository_uuid,
                plan.uid
            )
            .is_err()
        );
    }

    #[test]
    fn service_install_is_inert_and_uninstall_requires_acknowledged_deactivation() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let mut calls = 0;
        assert!(uninstall_loaded(&plan, &serde_json::to_vec(&plan).unwrap()).is_err());
        let result = control_with(
            &plan.home,
            &plan.repository_uuid,
            "deactivate",
            Some(&plan.digest),
            |args| {
                calls += 1;
                assert_eq!(args[0], "bootout");
                Ok(Observation::Success)
            },
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(result["scheduler_state"], "unloaded");
        let result = uninstall_loaded(&plan, &serde_json::to_vec(&plan).unwrap()).unwrap();
        assert_eq!(result["installed_files_removed"], true);
        assert!(!plan.unit_path.exists());
        assert!(!plan.directory.join("plan.json").exists());
    }

    #[test]
    fn unsafe_receipts_and_unacknowledged_deactivation_are_not_absence() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        assert!(read_control(&plan).unwrap().is_none());
        fs::create_dir(plan.directory.join("control.json")).unwrap();
        assert!(read_control(&plan).is_err());
        fs::remove_dir(plan.directory.join("control.json")).unwrap();
        let result = control_with(
            &plan.home,
            &plan.repository_uuid,
            "deactivate",
            Some(&plan.digest),
            |_| Ok(Observation::Unknown),
        )
        .unwrap();
        assert_eq!(result["scheduler_state"], "unknown");
        assert!(uninstall_loaded(&plan, &serde_json::to_vec(&plan).unwrap()).is_err());
        assert!(plan.unit_path.exists());
        assert!(install(&plan, "different-digest").is_err());
    }

    #[test]
    fn tick_receipts_are_bounded_and_do_not_claim_backlog_delivery() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_last_pass(&plan, 1, None, Some(&"x".repeat(32_768))).unwrap();
        assert!(fs::metadata(&plan.receipt_path).unwrap().len() <= MAX_RECEIPT_BYTES as u64);
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.outcome, "error");
        assert_eq!(receipt.error.unwrap().len(), 256);
        assert!(receipt.directories_reclaimed.is_none());
        let report = crate::ArtifactSweepReport {
            at_ms: 1,
            scope: "inline".into(),
            directories_reclaimed: 0,
            entries_reclaimed: 0,
            observed_logical_file_bytes: 0,
            preparation_cache_bytes_reclaimed: 0,
            bytes_accounting_complete: true,
            blockers: crate::ArtifactSweepBlockerSummary::default(),
            headroom_threshold_bytes: crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
            complete: false,
            budget_ms: 250,
            disk_pressured: false,
            legacy_unscoped_state: crate::ArtifactSweepLegacyUnscopedState::UnknownPending,
            artifact_lane: crate::ArtifactSweepLane::Ran,
            checkout_trash: crate::CheckoutTrashBacklog::default(),
            auto_cleanup: None,
        };
        write_last_pass(&plan, 2, Some(&report), None).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(
            receipt.legacy_unscoped_state.as_deref(),
            Some("unknown_pending")
        );
        assert_eq!(receipt.outcome, "sweep_paused");
    }

    fn empty_pass(
        lane: crate::ArtifactSweepLane,
        trash: crate::CheckoutTrashBacklog,
    ) -> crate::ArtifactSweepReport {
        crate::ArtifactSweepReport {
            at_ms: 1,
            scope: "drain".into(),
            directories_reclaimed: 0,
            entries_reclaimed: 0,
            observed_logical_file_bytes: 0,
            preparation_cache_bytes_reclaimed: 0,
            bytes_accounting_complete: true,
            blockers: crate::ArtifactSweepBlockerSummary::default(),
            headroom_threshold_bytes: crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
            complete: false,
            budget_ms: 5000,
            disk_pressured: false,
            legacy_unscoped_state: crate::ArtifactSweepLegacyUnscopedState::Clear,
            artifact_lane: lane,
            checkout_trash: trash,
            auto_cleanup: None,
        }
    }

    /// Entries that leave the deletable backlog by changing identity,
    /// reaching the failure cap or being in use are held back, never counted
    /// as drained: a backlog that only lost such entries is not draining,
    /// even when its oldest entry moved forward.
    #[test]
    fn entries_held_back_are_not_counted_as_drained() {
        let previous = trash(20, Some(5), 0);
        let held = crate::CheckoutTrashBacklog {
            identity_changed: 3,
            identity_changed_device: 3,
            failing: 2,
            in_use: 1,
            ..trash(14, Some(9), 0)
        };
        let drain = trash_drain_since(Some(&previous), &held).unwrap();
        assert_eq!(drain.entries, 0, "{drain:?}");
        assert_eq!(drain.held_back, 6, "{drain:?}");
        assert!(!drain.draining, "{drain:?}");

        let deleted_too = crate::CheckoutTrashBacklog {
            deletable: 10,
            ..held
        };
        let drain = trash_drain_since(Some(&previous), &deleted_too).unwrap();
        assert_eq!(drain.entries, 4, "{drain:?}");
        assert!(drain.draining);

        // Entries already held back at the previous pass are not new.
        let drain = trash_drain_since(Some(&held), &held).unwrap();
        assert_eq!((drain.entries, drain.held_back), (0, 0));
    }

    /// Confirmed entries whose identity changed neither count as deletable
    /// nor raise the stalled-deleter advice once everything else drained:
    /// the receipt names them as the cause and stays silent.
    #[test]
    fn identity_changed_entries_are_explained_but_never_advised() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let kept = crate::CheckoutTrashBacklog {
            recorded: 18,
            identity_changed: 18,
            identity_changed_device: 18,
            ..crate::CheckoutTrashBacklog::default()
        };
        let mut finished = empty_pass(crate::ArtifactSweepLane::Ran, kept);
        finished.complete = true;
        for pass in 0..=UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
            write_last_pass(&plan, 1 + pass, Some(&finished), None).unwrap();
        }
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert!(receipt.passes_without_reclaim > UNRECLAIMED_PASSES_ADVICE_THRESHOLD);
        assert_eq!(
            receipt.reclaimed_nothing_because.as_deref(),
            Some("trash_entries_identity_changed")
        );
        assert_eq!(receipt.trash.unwrap().identity_changed, 18);
        assert!(reclaim_advice(&plan.home, &plan.repository_uuid).is_none());
    }

    /// Every pass says per lane what it found, and a pass that reclaimed
    /// nothing records the one cause; the run of empty passes survives a
    /// failed pass and ends at the first pass that reclaims.
    #[test]
    fn receipts_explain_empty_passes_and_count_them() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let yielded = empty_pass(
            crate::ArtifactSweepLane::GcLockHeld,
            crate::CheckoutTrashBacklog::default(),
        );
        write_last_pass(&plan, 10, Some(&yielded), None).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.artifact_lane.as_deref(), Some("gc_lock_held"));
        assert_eq!(
            receipt.reclaimed_nothing_because.as_deref(),
            Some("artifact_lane_yielded_to_worker")
        );
        assert_eq!(receipt.passes_without_reclaim, 1);
        assert_eq!(receipt.unreclaimed_since_unix_ms, Some(10));

        let stuck = crate::CheckoutTrashBacklog {
            recorded: 200,
            pending: 180,
            stale_pending: 180,
            deletable: 20,
            ..crate::CheckoutTrashBacklog::default()
        };
        write_last_pass(
            &plan,
            20,
            Some(&empty_pass(crate::ArtifactSweepLane::Ran, stuck)),
            None,
        )
        .unwrap();
        write_last_pass(&plan, 30, None, Some("broker open failed")).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.outcome, "error");
        assert_eq!(
            receipt.passes_without_reclaim, 2,
            "a failed pass keeps the run"
        );
        assert_eq!(receipt.unreclaimed_since_unix_ms, Some(10));

        let confirming = crate::CheckoutTrashBacklog {
            confirmed_this_pass: 180,
            deletable: 200,
            ..crate::CheckoutTrashBacklog::default()
        };
        write_last_pass(
            &plan,
            40,
            Some(&empty_pass(crate::ArtifactSweepLane::Ran, confirming)),
            None,
        )
        .unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.passes_without_reclaim, 0);
        assert_eq!(receipt.unreclaimed_since_unix_ms, None);
        assert_eq!(receipt.reclaimed_nothing_because, None);
        assert_eq!(receipt.trash.unwrap().confirmed_this_pass, 180);
        assert!(fs::metadata(&plan.receipt_path).unwrap().len() <= MAX_RECEIPT_BYTES as u64);
    }

    fn trash(deletable: usize, oldest: Option<i64>, stale: usize) -> crate::CheckoutTrashBacklog {
        crate::CheckoutTrashBacklog {
            recorded: deletable + stale,
            deletable,
            pending: stale,
            stale_pending: stale,
            oldest_deletable_created_ms: oldest,
            ..crate::CheckoutTrashBacklog::default()
        }
    }

    /// `broker status` speaks only after the threshold of empty passes, for
    /// a deleter that is not getting through confirmed trash; that cause
    /// wins over a lane that yielded to the detached worker.
    #[test]
    fn status_advice_names_a_stalled_deleter_after_two_hours_of_empty_passes() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let stalled = trash(20, Some(5), 0);
        for pass in 0..UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
            assert!(
                reclaim_advice(&plan.home, &plan.repository_uuid).is_none(),
                "no advice before the threshold (pass {pass})"
            );
            write_last_pass(
                &plan,
                100 + pass,
                Some(&empty_pass(crate::ArtifactSweepLane::GcLockHeld, stalled)),
                None,
            )
            .unwrap();
        }
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(
            receipt.reclaimed_nothing_because.as_deref(),
            Some("trash_not_draining")
        );
        assert_eq!(receipt.trash_entries_drained, Some(0));
        let advice = reclaim_advice(&plan.home, &plan.repository_uuid).expect("advice");
        assert_eq!(advice.id, "storage.gc-service-reclaiming-nothing");
        assert_eq!(advice.commands[0], "aethyme broker gc trash drain --json");
    }

    /// Trash rows the proofs keep (identity changed, session in use) are
    /// never advised, and do not hide the lane that actually blocked.
    #[test]
    fn rows_the_proofs_keep_are_explained_but_never_advised() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let kept = trash(0, None, 30);
        write_last_pass(
            &plan,
            1,
            Some(&empty_pass(crate::ArtifactSweepLane::GcLockHeld, kept)),
            None,
        )
        .unwrap();
        assert_eq!(
            read_last_pass(&plan)
                .unwrap()
                .unwrap()
                .reclaimed_nothing_because
                .as_deref(),
            Some("artifact_lane_yielded_to_worker")
        );
        let mut finished = empty_pass(crate::ArtifactSweepLane::Ran, kept);
        finished.complete = true;
        for pass in 0..UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
            write_last_pass(&plan, 2 + pass, Some(&finished), None).unwrap();
        }
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert!(receipt.passes_without_reclaim > UNRECLAIMED_PASSES_ADVICE_THRESHOLD);
        assert_eq!(
            receipt.reclaimed_nothing_because.as_deref(),
            Some("trash_entries_kept_by_proofs")
        );
        assert!(reclaim_advice(&plan.home, &plan.repository_uuid).is_none());
    }

    /// While the paced deleter works through the backlog (fewer deletable
    /// entries, or the oldest one moving forward), passes count as
    /// reclaiming and nothing says the deleter is stalled.
    #[test]
    fn a_shrinking_backlog_counts_as_reclaim() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let mut deletable = 200;
        write_last_pass(
            &plan,
            1,
            Some(&empty_pass(
                crate::ArtifactSweepLane::GcLockHeld,
                trash(deletable, Some(10), 0),
            )),
            None,
        )
        .unwrap();
        for pass in 0..UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
            deletable -= 10;
            write_last_pass(
                &plan,
                2 + pass,
                Some(&empty_pass(
                    crate::ArtifactSweepLane::GcLockHeld,
                    trash(deletable, Some(10), 0),
                )),
                None,
            )
            .unwrap();
            let receipt = read_last_pass(&plan).unwrap().unwrap();
            assert_eq!(receipt.passes_without_reclaim, 0, "pass {pass}");
            assert_eq!(receipt.trash_entries_drained, Some(10));
            assert_eq!(receipt.reclaimed_nothing_because, None);
        }
        // Same count, but the oldest entry moved forward: still draining.
        write_last_pass(
            &plan,
            50,
            Some(&empty_pass(
                crate::ArtifactSweepLane::GcLockHeld,
                trash(deletable, Some(11), 0),
            )),
            None,
        )
        .unwrap();
        assert_eq!(
            read_last_pass(&plan)
                .unwrap()
                .unwrap()
                .passes_without_reclaim,
            0
        );
        assert!(reclaim_advice(&plan.home, &plan.repository_uuid).is_none());
    }

    /// A receipt an older binary wrote, without the per-lane fields, still
    /// reads.
    #[test]
    fn receipts_without_per_lane_fields_still_read() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let old = json!({
            "schema": RECEIPT_SCHEMA,
            "repository_uuid": plan.repository_uuid,
            "generation": plan.generation,
            "started_at_unix_ms": 1,
            "finished_at_unix_ms": 2,
            "outcome": "sweep_paused",
            "directories_reclaimed": 0,
            "budget_ms": 5000,
            "disk_pressured": false,
            "legacy_unscoped_state": "unknown_pending",
            "error": null
        });
        fs::write(&plan.receipt_path, serde_json::to_vec(&old).unwrap()).unwrap();
        fs::set_permissions(&plan.receipt_path, fs::Permissions::from_mode(0o600)).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.passes_without_reclaim, 0);
        assert!(receipt.trash.is_none());
        write_last_pass(
            &plan,
            3,
            Some(&empty_pass(
                crate::ArtifactSweepLane::GcLockHeld,
                crate::CheckoutTrashBacklog::default(),
            )),
            None,
        )
        .unwrap();
        assert_eq!(
            read_last_pass(&plan)
                .unwrap()
                .unwrap()
                .passes_without_reclaim,
            1
        );
    }

    use crate::scheduled_service::launchd::LabelState;

    /// Leave an older installation's record in place of `plan`'s: a plan
    /// file naming another digest and a runtime at `router`, and, when
    /// `unit` is set, a unit file with other content.
    fn stale_record(plan: &Plan, router: &Path, unit: bool) {
        install_fixture(plan);
        let old = json!({
            "schema": PLAN_SCHEMA,
            "digest": "0".repeat(64),
            "runtime_version": "0.8.65",
            "router": router,
        });
        let path = plan.directory.join("plan.json");
        fs::remove_file(&path).unwrap();
        fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::remove_file(&plan.unit_path).unwrap();
        if unit {
            fs::write(&plan.unit_path, b"<plist>old</plist>").unwrap();
            fs::set_permissions(&plan.unit_path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    fn archived_plans(plan: &Plan) -> Vec<PathBuf> {
        fs::read_dir(plan.directory.join(RECORD_ARCHIVE_DIRECTORY))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path().join("plan.json"))
                    .filter(|path| path.is_file())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn status_reports_a_record_whose_unit_and_runtime_are_gone() {
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let result =
            control_dead_record(&plan.home, &plan.repository_uuid, "status", None, |_, _| {
                Ok(LabelState::NotLoaded)
            })
            .unwrap()
            .unwrap();
        assert_eq!(result["installation_state"], "stale_record");
        assert_eq!(result["record"]["unit_file"], "missing");
        assert_eq!(result["record"]["recorded_runtime_present"], false);
        assert_eq!(result["record"]["recorded_runtime_version"], "0.8.65");
        assert_eq!(result["record"]["scheduler_state"], "not_loaded");
        assert_eq!(
            result["record"]["replaceable_because"],
            "unit_file_missing_and_label_not_loaded"
        );
        // An installation with its unit is not a stale record.
        let (_other, installed) = fixture();
        install_fixture(&installed);
        assert!(
            control_dead_record(
                &installed.home,
                &installed.repository_uuid,
                "status",
                None,
                |_, _| Ok(LabelState::NotLoaded),
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn install_replaces_only_a_provably_dead_record_and_archives_it() {
        // Unit gone, label unknown: no proof, the record stays.
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        assert!(install_replacing_dead_record(&plan, |_, _| Ok(LabelState::Unknown)).is_err());
        assert!(archived_plans(&plan).is_empty());
        // Unit gone, label not loaded: archived, then the new plan installed.
        let (created, archive) =
            install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).unwrap();
        assert!(archive.unwrap().join("plan.json").is_file());
        assert_eq!(archived_plans(&plan).len(), 1);
        assert!(created.contains(&plan.unit_path), "{created:?}");
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(&plan).unwrap()
        );

        // A loaded, different service is never replaced.
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), true);
        assert!(install_replacing_dead_record(&plan, |_, _| Ok(LabelState::Loaded)).is_err());
        assert_eq!(fs::read(&plan.unit_path).unwrap(), b"<plist>old</plist>");

        // Its unit in place but its runtime gone, and not loaded: the old
        // unit leaves LaunchAgents for the archive and the new one goes in.
        let (created, archive) =
            install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).unwrap();
        assert!(archive.unwrap().join("unit.plist").is_file());
        assert_eq!(fs::read(&plan.unit_path).unwrap(), plan.unit.as_bytes());
        assert!(created.contains(&plan.unit_path), "{created:?}");

        // Its unit and runtime in place, not loaded: not proven dead.
        let (_temp, plan) = fixture();
        stale_record(&plan, &plan.router, true);
        assert!(install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).is_err());
    }

    #[test]
    fn uninstall_finishes_removing_a_dead_record() {
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let old_digest = "0".repeat(64);
        // The exact recorded digest is required.
        assert!(
            control_dead_record(
                &plan.home,
                &plan.repository_uuid,
                "uninstall",
                Some(&plan.digest),
                |_, _| Ok(LabelState::NotLoaded),
            )
            .is_err()
        );
        // Launchd must confirm the label is not loaded.
        assert!(
            control_dead_record(
                &plan.home,
                &plan.repository_uuid,
                "uninstall",
                Some(&old_digest),
                |_, _| Ok(LabelState::Unknown),
            )
            .is_err()
        );
        assert!(plan.directory.join("plan.json").is_file());
        let result = control_dead_record(
            &plan.home,
            &plan.repository_uuid,
            "uninstall",
            Some(&old_digest),
            |_, _| Ok(LabelState::NotLoaded),
        )
        .unwrap()
        .unwrap();
        assert_eq!(result["installed_files_removed"], true);
        assert!(!plan.directory.join("plan.json").exists());
        assert_eq!(archived_plans(&plan).len(), 1);
    }

    #[test]
    fn plan_reports_a_replaceable_record() {
        let (temp, plan) = fixture();
        assert!(
            existing_installation_with(&plan, |_, _| Ok(LabelState::NotLoaded))
                .unwrap()
                .is_none()
        );
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let existing = existing_installation_with(&plan, |_, _| Ok(LabelState::NotLoaded))
            .unwrap()
            .unwrap();
        assert_eq!(existing["replaceable"], true);
        assert_eq!(existing["recorded_plan_digest"], "0".repeat(64));
    }

    #[test]
    fn label_state_maps_print_exits_and_needs_both_domains_for_not_loaded() {
        use crate::scheduled_service::launchd::{combine_domains, print_exit_state};
        assert_eq!(print_exit_state(Some(0)), LabelState::Loaded);
        assert_eq!(print_exit_state(Some(113)), LabelState::NotLoaded);
        assert_eq!(print_exit_state(Some(1)), LabelState::Unknown);
        assert_eq!(print_exit_state(Some(5)), LabelState::Unknown);
        assert_eq!(print_exit_state(None), LabelState::Unknown);
        let states = [
            LabelState::Loaded,
            LabelState::NotLoaded,
            LabelState::Unknown,
        ];
        for gui in states {
            for user in states {
                let expected = if gui == LabelState::Loaded || user == LabelState::Loaded {
                    LabelState::Loaded
                } else if gui == LabelState::NotLoaded && user == LabelState::NotLoaded {
                    LabelState::NotLoaded
                } else {
                    LabelState::Unknown
                };
                assert_eq!(combine_domains(gui, user), expected, "{gui:?} {user:?}");
            }
        }
    }

    /// The wedge a crash between the unit and plan moves used to leave: a
    /// unit with no plan. Status reports it, install replaces it, and
    /// uninstall removes it with the unit's digest, once launchd says the
    /// label is not loaded.
    #[test]
    fn a_unit_without_its_plan_is_a_recoverable_stale_record() {
        let (_temp, plan) = fixture();
        stale_record(&plan, &plan.router, true);
        fs::remove_file(plan.directory.join("plan.json")).unwrap();
        let result =
            control_dead_record(&plan.home, &plan.repository_uuid, "status", None, |_, _| {
                Ok(LabelState::NotLoaded)
            })
            .unwrap()
            .unwrap();
        assert_eq!(result["installation_state"], "stale_record");
        assert_eq!(result["record"]["plan_file"], "missing");
        assert_eq!(
            result["record"]["replaceable_because"],
            "plan_missing_and_label_not_loaded"
        );
        let unit_digest = digest(b"<plist>old</plist>");
        assert_eq!(result["record"]["recorded_unit_digest"], unit_digest);
        // Unknown: nothing moves.
        assert!(
            control_dead_record(
                &plan.home,
                &plan.repository_uuid,
                "uninstall",
                Some(&unit_digest),
                |_, _| Ok(LabelState::Unknown),
            )
            .is_err()
        );
        assert!(plan.unit_path.is_file());
        // Install replaces it once launchd confirms the label is unloaded.
        let (created, archive) =
            install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).unwrap();
        assert!(archive.unwrap().join("unit.plist").is_file());
        assert!(created.contains(&plan.unit_path), "{created:?}");

        // Uninstall finishes removing the same wedge, confirmed by unit digest.
        let (_temp, plan) = fixture();
        stale_record(&plan, &plan.router, true);
        fs::remove_file(plan.directory.join("plan.json")).unwrap();
        assert!(
            control_dead_record(
                &plan.home,
                &plan.repository_uuid,
                "uninstall",
                Some(&"0".repeat(64)),
                |_, _| Ok(LabelState::NotLoaded),
            )
            .is_err()
        );
        let result = control_dead_record(
            &plan.home,
            &plan.repository_uuid,
            "uninstall",
            Some(&unit_digest),
            |_, _| Ok(LabelState::NotLoaded),
        )
        .unwrap()
        .unwrap();
        assert_eq!(result["installed_files_removed"], true);
        assert!(!plan.unit_path.exists());
    }

    #[test]
    fn install_decides_under_the_installer_claim() {
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let held =
            crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid).unwrap();
        let mut asked = false;
        let error = install_replacing_dead_record(&plan, |_, _| {
            asked = true;
            Ok(LabelState::NotLoaded)
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
        assert!(!asked, "launchd must not be asked before the claim is held");
        assert!(archived_plans(&plan).is_empty());
        drop(held);
        install_replacing_dead_record(&plan, |_, _| Ok(LabelState::NotLoaded)).unwrap();
        assert_eq!(archived_plans(&plan).len(), 1);
    }

    #[test]
    fn archives_are_pruned_to_the_newest_five_numeric_names() {
        let (temp, plan) = fixture();
        let archives = plan.directory.join(RECORD_ARCHIVE_DIRECTORY);
        install_fixture(&plan);
        fs::create_dir(&archives).unwrap();
        for stamp in [10_u64, 20, 30, 40, 50] {
            fs::create_dir(archives.join(stamp.to_string())).unwrap();
        }
        fs::create_dir(archives.join("notes")).unwrap();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let newest = archive_record(&record).unwrap();
        let mut names: Vec<String> = fs::read_dir(&archives)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let newest = newest.file_name().unwrap().to_string_lossy().into_owned();
        let mut expected = vec!["20", "30", "40", "50", "notes", newest.as_str()];
        expected.sort();
        assert_eq!(names, expected);
    }

    #[test]
    fn archiving_refuses_a_symlinked_archive_directory_or_unit() {
        use std::os::unix::fs::symlink;
        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let elsewhere = temp.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        symlink(&elsewhere, plan.directory.join(RECORD_ARCHIVE_DIRECTORY)).unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert!(archive_record(&record).is_err());
        assert!(plan.directory.join("plan.json").is_file());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);

        let (temp, plan) = fixture();
        stale_record(&plan, &temp.path().join("gone/aethyme"), false);
        let target = temp.path().join("foreign.plist");
        fs::write(&target, b"foreign").unwrap();
        symlink(&target, &plan.unit_path).unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert!(record.unit_present);
        assert!(archive_record(&record).is_err());
        assert!(plan.directory.join("plan.json").is_file());
        assert_eq!(fs::read(&target).unwrap(), b"foreign");
    }

    #[test]
    fn a_cross_volume_unit_move_copies_syncs_then_removes() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("unit.plist");
        let destination = temp.path().join("archived.plist");
        fs::write(&source, b"unit bytes").unwrap();
        move_file_with(&source, &destination, |_, _| {
            Err(io::Error::from_raw_os_error(libc::EXDEV))
        })
        .unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(&destination).unwrap(), b"unit bytes");
        // Any other rename failure leaves the source where it was.
        fs::write(&source, b"unit bytes").unwrap();
        assert!(
            move_file_with(&source, &temp.path().join("other"), |_, _| {
                Err(io::Error::from_raw_os_error(libc::EACCES))
            })
            .is_err()
        );
        assert!(source.is_file());
    }

    /// A newer runtime pair beside the fixture's, as an update installs it.
    fn newer_runtime(plan: &Plan) -> RuntimePair {
        let version_directory = plan.managed_root.join("versions/v0.8.51-test");
        fs::create_dir_all(&version_directory).unwrap();
        let router = version_directory.join("aethyme");
        let engine = version_directory.join("aethyme-engine-cli");
        fs::write(&router, b"newer router fixture").unwrap();
        fs::write(&engine, b"newer engine fixture").unwrap();
        fs::set_permissions(&router, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o700)).unwrap();
        RuntimePair {
            managed_root: plan.managed_root.clone(),
            version_directory,
            runtime_version: "0.8.51".into(),
            runtime_build_identity: "0.8.51 (build_revision=fixture)".into(),
            router_sha256: binary_digest(&router).unwrap(),
            engine_sha256: binary_digest(&engine).unwrap(),
            router,
            engine,
        }
    }

    fn refreshed_plan(plan: &Plan, runtime: &RuntimePair) -> Plan {
        Plan::from_runtime(
            &plan.repository,
            &plan.repository_uuid,
            &plan.home,
            plan.uid,
            runtime,
        )
        .unwrap()
    }

    fn assert_unchanged(plan: &Plan) {
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(plan).unwrap()
        );
        assert_eq!(fs::read(&plan.unit_path).unwrap(), plan.unit.as_bytes());
        assert!(archived_plans(plan).is_empty());
    }

    #[test]
    fn refresh_of_a_loaded_service_republishes_and_rebootstraps_it() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let fresh = refreshed_plan(&plan, &runtime);
        let mut calls: Vec<Vec<String>> = Vec::new();
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, label| {
                assert_eq!(label, plan.label);
                Ok(LabelState::Loaded)
            },
            |args| {
                calls.push(args.to_vec());
                Ok(Observation::Success)
            },
        );
        assert_eq!(outcome.outcome, "refreshed_and_reloaded", "{outcome:?}");
        assert_eq!(outcome.scheduler_state, "loaded");
        assert!(!outcome.keep_previous_runtime);
        assert_eq!(outcome.plan_digest.as_deref(), Some(fresh.digest.as_str()));
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0],
            [
                "bootout".to_string(),
                format!("gui/{}/{}", plan.uid, plan.label)
            ]
        );
        assert_eq!(calls[1][0], "bootstrap");
        assert_eq!(calls[1][2], fresh.unit_path.to_string_lossy());
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(&fresh).unwrap()
        );
        assert_eq!(fs::read(&plan.unit_path).unwrap(), fresh.unit.as_bytes());
        let archive = outcome.archived_to.clone().unwrap();
        assert_eq!(
            fs::read(archive.join("plan.json")).unwrap(),
            serde_json::to_vec(&plan).unwrap()
        );
        assert_eq!(
            fs::read(archive.join("unit.plist")).unwrap(),
            plan.unit.as_bytes()
        );
        let control = read_control(&fresh).unwrap().unwrap();
        assert_eq!(control.action, "refresh");
        assert_eq!(control.scheduler_state, "loaded");
        assert_eq!(control.operation_result, "acknowledged");
        let receipt =
            read_bounded_json(&plan.directory.join("last-refresh.json"), plan.uid).unwrap();
        assert_eq!(receipt["outcome"], "refreshed_and_reloaded");
        // The refreshed record loads and is current: a second refresh is a no-op.
        let again = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| panic!("launchd is not asked about a current record"),
            |_| panic!("launchctl is not run for a current record"),
        );
        assert_eq!(again.outcome, "already_current");
    }

    #[test]
    fn refresh_of_an_unloaded_service_republishes_without_launchctl() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let fresh = refreshed_plan(&plan, &runtime);
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded", "{outcome:?}");
        assert!(!outcome.keep_previous_runtime);
        assert_eq!(fs::read(&plan.unit_path).unwrap(), fresh.unit.as_bytes());
        assert_eq!(archived_plans(&plan).len(), 1);
        assert!(read_control(&fresh).unwrap().is_none());
    }

    #[test]
    fn refresh_with_an_unknown_label_changes_nothing_and_keeps_the_old_bundle() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.51-test"),
            || Ok(runtime.clone()),
            |_, _| Ok(LabelState::Unknown),
            |_| panic!("nothing is run without launchd's answer"),
        );
        assert_eq!(report.outcomes.len(), 1);
        assert_eq!(report.outcomes[0].outcome, "label_state_unknown");
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
        // The attempt is recorded beside the plan.
        let receipt =
            read_bounded_json(&plan.directory.join("last-refresh.json"), plan.uid).unwrap();
        assert_eq!(receipt["outcome"], "label_state_unknown");
    }

    #[test]
    fn update_refresh_skips_services_bound_to_the_bundle_it_selected() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        // Reinstalling the bundle the service already runs: nothing to do.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.50-test"),
            || panic!("no runtime is resolved when no service needs it"),
            |_, _| panic!("launchd is not asked"),
            |_| panic!("launchctl is not run"),
        );
        assert!(report.outcomes.is_empty());
        assert!(report.protected_bundles.is_empty());
        // Another installation's services are never touched.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.home.join("other-install/.aethyme-managed"),
            std::ffi::OsStr::new("v0.8.51-test"),
            || panic!("no runtime is resolved for another installation"),
            |_, _| panic!("launchd is not asked"),
            |_| panic!("launchctl is not run"),
        );
        assert!(report.outcomes.is_empty());
        assert_unchanged(&plan);
    }

    #[test]
    fn a_refresh_failure_is_reported_and_never_fails_the_update() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let active = std::ffi::OsStr::new("v0.8.51-test");
        // The new pair cannot be verified and launchd says the job is loaded:
        // nothing changes, the error is reported, the old bundle is kept.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            active,
            || Err(io::Error::other("new runtime pair is not verifiable")),
            |_, _| Ok(LabelState::Loaded),
            |_| panic!("launchctl is not run when the refresh failed"),
        );
        let outcome = &report.outcomes[0];
        assert_eq!(outcome.outcome, "refresh_failed");
        assert!(
            outcome
                .error
                .as_deref()
                .is_some_and(|error| error.contains("not verifiable"))
        );
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
        // Not loaded: nothing can run the old bundle, so it is not kept.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            active,
            || Err(io::Error::other("new runtime pair is not verifiable")),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("launchctl is not run"),
        );
        assert_eq!(report.outcomes[0].outcome, "refresh_failed");
        assert!(report.protected_bundles.is_empty());
        // A launchctl that cannot be run is an error in the outcome too.
        let runtime = newer_runtime(&plan);
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            active,
            || Ok(runtime.clone()),
            |_, _| Err(io::Error::other("launchctl unavailable")),
            |_| panic!("launchctl is not run"),
        );
        assert_eq!(report.outcomes[0].outcome, "label_state_unknown");
        assert!(report.outcomes[0].error.is_some());
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
    }

    #[test]
    fn a_service_mid_tick_keeps_its_bundle_and_is_left_alone() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        // A running tick holds the installer claim for its whole pass.
        let tick =
            crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid).unwrap();
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.51-test"),
            || Ok(runtime.clone()),
            |_, _| panic!("launchd is not asked without the claim"),
            |_| panic!("launchctl is not run without the claim"),
        );
        drop(tick);
        assert_eq!(report.outcomes[0].outcome, "refresh_failed");
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
    }

    #[test]
    fn a_failed_publish_puts_the_previous_record_back() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        // A directory where the publisher's scratch file goes makes every
        // publish fail after the record was archived.
        fs::create_dir(plan.directory.join(".install.pending")).unwrap();
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::Loaded),
            |_| panic!("nothing is reloaded after a failed publish"),
        );
        assert_eq!(outcome.outcome, "refresh_failed_restored", "{outcome:?}");
        assert!(outcome.error.is_some());
        assert!(outcome.keep_previous_runtime, "the old job is still loaded");
        assert_unchanged(&plan);
        load(&plan.home, &plan.repository_uuid).unwrap();
    }

    #[test]
    fn an_unrestored_refresh_is_advised_and_repaired_by_refresh() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let fresh = refreshed_plan(&plan, &runtime);
        let mut out = RefreshOutcome::new(&plan.repository_uuid);
        {
            let claim = crate::pr_watch_service_install::claim_service_directory(
                &plan.home,
                &plan.directory,
                plan.uid,
            )
            .unwrap();
            let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
            let archive = archive_record(&record).unwrap();
            fs::create_dir(plan.directory.join(".install.pending")).unwrap();
            let error = publish_or_restore(
                &fresh,
                &record,
                &archive,
                &claim,
                |_, _, _, _| Err(io::Error::other("injected restore failure")),
                &mut out,
            )
            .unwrap_err();
            assert!(error.to_string().contains("injected restore failure"));
            assert_eq!(out.outcome, "refresh_failed_unrestored");
            out.archived_to = Some(archive);
            write_refresh_receipt(&plan.home, &plan.repository_uuid, &out).unwrap();
        }
        assert!(!plan.directory.join("plan.json").exists());
        assert!(!plan.unit_path.exists());
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-record-interrupted");
        assert_eq!(advice.commands, vec![REFRESH_COMMAND.to_string()]);
        let status =
            control_dead_record(&plan.home, &plan.repository_uuid, "status", None, |_, _| {
                panic!("status of an interrupted refresh needs no launchd answer")
            })
            .unwrap()
            .unwrap();
        assert_eq!(status["installation_state"], "refresh_interrupted");
        assert_eq!(status["next_action"], REFRESH_COMMAND);
        // `refresh` puts the record back, then refreshes it.
        fs::remove_dir(plan.directory.join(".install.pending")).unwrap();
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is not bootstrapped"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded", "{outcome:?}");
        assert_eq!(fs::read(&plan.unit_path).unwrap(), fresh.unit.as_bytes());
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
    }

    fn write_private(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn restoring_keeps_a_newer_receipt_and_still_restores_the_unit() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_private(&plan.directory.join("last-error.json"), b"{\"older\":true}");
        let mut out = RefreshOutcome::new(&plan.repository_uuid);
        {
            let _claim = crate::pr_watch_service_install::claim_service_directory(
                &plan.home,
                &plan.directory,
                plan.uid,
            )
            .unwrap();
            let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
            let archive = archive_record(&record).unwrap();
            assert!(archive.join("last-error.json").is_file());
            out.outcome = "refresh_failed_unrestored";
            out.archived_to = Some(archive);
            write_refresh_receipt(&plan.home, &plan.repository_uuid, &out).unwrap();
        }
        // The still-loaded job's tick fails without a plan and leaves a
        // newer error receipt, without the installer claim.
        write_private(&plan.directory.join("last-error.json"), b"{\"newer\":true}");
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&newer_runtime(&plan)),
            |_, _| Ok(LabelState::Unknown),
            |_| panic!("nothing is run without launchd's answer"),
        );
        assert_eq!(outcome.outcome, "label_state_unknown", "{outcome:?}");
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(&plan).unwrap()
        );
        assert_eq!(fs::read(&plan.unit_path).unwrap(), plan.unit.as_bytes());
        assert_eq!(
            fs::read(plan.directory.join("last-error.json")).unwrap(),
            b"{\"newer\":true}"
        );
        let archive = out.archived_to.unwrap();
        assert_eq!(
            fs::read(archive.join("last-error.json")).unwrap(),
            b"{\"older\":true}"
        );
        load(&plan.home, &plan.repository_uuid).unwrap();
    }

    #[test]
    fn a_plan_without_its_unit_is_advised() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        fs::remove_file(&plan.unit_path).unwrap();
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-unit-missing");
    }

    fn unconfirmed_control(plan: &Plan) {
        write_control(
            plan,
            &ControlReceipt {
                schema: CONTROL_SCHEMA.to_string(),
                plan_digest: plan.digest.clone(),
                generation: plan.generation.clone(),
                action: "refresh".to_string(),
                scheduler_state: "unknown".to_string(),
                operation_result: "refused".to_string(),
                observed_at_unix_ms: 1,
            },
        )
        .unwrap();
    }

    #[test]
    fn an_unconfirmed_load_is_advised_and_retried_by_status() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
        unconfirmed_control(&plan);
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-load-unconfirmed");
        assert!(advice.commands.contains(&format!(
            "aethyme broker gc service activate --confirm {}",
            plan.digest
        )));
        // Another repository's marker: no retry, no launchd call.
        assert!(
            retry_unconfirmed_load_with(
                &plan.home,
                &plan.repository_uuid,
                "00000000-0000-4000-8000-000000000000",
                &plan.repository,
                |_, _| panic!("launchd is not asked"),
                |_| panic!("launchctl is not run"),
            )
            .unwrap()
            .is_none()
        );
        // Unknown: nothing is run and the advice stays.
        let retry = retry_unconfirmed_load_with(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            |_, _| Ok(LabelState::Unknown),
            |_| panic!("launchctl is not run without launchd's answer"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(retry["retried"], false);
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_some());
        // Not loaded: bootstrapped once, and the acknowledgement clears it.
        let mut calls = Vec::new();
        let retry = retry_unconfirmed_load_with(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            |_, _| Ok(LabelState::NotLoaded),
            |args| {
                calls.push(args.to_vec());
                Ok(Observation::Success)
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(retry["retried"], true);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0][0], "bootstrap");
        assert_eq!(
            read_control(&plan).unwrap().unwrap().operation_result,
            "acknowledged"
        );
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
        // Loaded after all: the observation clears the advice without a call.
        unconfirmed_control(&plan);
        retry_unconfirmed_load_with(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            |_, _| Ok(LabelState::Loaded),
            |_| panic!("a loaded job is not bootstrapped again"),
        )
        .unwrap()
        .unwrap();
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
    }

    #[test]
    fn the_update_walk_stops_at_its_budget_and_keeps_the_bundle() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let report = refresh_for_update_within(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.51-test"),
            std::time::Instant::now(),
            || panic!("no runtime is resolved past the budget"),
            |_, _| panic!("launchd is not asked past the budget"),
            |_| panic!("launchctl is not run past the budget"),
        );
        let outcome = &report.outcomes[0];
        assert_eq!(outcome.outcome, "label_state_unknown");
        assert_eq!(outcome.kept_bundle.as_deref(), Some("v0.8.50-test"));
        assert_eq!(
            report.protected_bundles,
            vec![std::ffi::OsString::from("v0.8.50-test")]
        );
        assert_unchanged(&plan);
        let receipt =
            read_bounded_json(&plan.directory.join("last-refresh.json"), plan.uid).unwrap();
        assert_eq!(receipt["outcome"], "label_state_unknown");
    }

    #[test]
    fn a_refused_bootout_keeps_the_old_bundle() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let mut calls = 0;
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::Loaded),
            |_| {
                calls += 1;
                Ok(Observation::Refused)
            },
        );
        assert_eq!(calls, 1, "no bootstrap after a refused bootout");
        assert_eq!(outcome.outcome, "refreshed_reload_unconfirmed");
        assert!(outcome.keep_previous_runtime);
    }

    #[test]
    fn a_unit_that_differs_from_its_plan_is_never_repaired_automatically() {
        let (temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let missing = temp.path().join("gone");
        // Bind the record to a runtime that is gone, as two updates leave it.
        let mut stale = RuntimePair {
            managed_root: plan.managed_root.clone(),
            version_directory: plan.managed_root.join("versions/v0.8.40-gone"),
            runtime_version: plan.runtime_version.clone(),
            runtime_build_identity: plan.runtime_build_identity.clone(),
            router: PathBuf::new(),
            engine: PathBuf::new(),
            router_sha256: plan.router_sha256.clone(),
            engine_sha256: plan.engine_sha256.clone(),
        };
        stale.router = stale.version_directory.join("aethyme");
        stale.engine = stale.version_directory.join("aethyme-engine-cli");
        let stale_plan = refreshed_plan(&plan, &stale);
        fs::remove_file(plan.directory.join("plan.json")).unwrap();
        fs::remove_file(&plan.unit_path).unwrap();
        install_fixture(&stale_plan);
        select_current(&plan, "v0.8.51-test");
        automatic_refresh_proof(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            &runtime.router,
        )
        .unwrap();
        // Only the current selection may rebind it by itself.
        assert_eq!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                &plan.router,
            ),
            Err("running_runtime_is_not_the_current_selection")
        );
        // Another repository's marker, or another repository: advice only.
        assert!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                "00000000-0000-4000-8000-000000000000",
                &plan.repository,
                &runtime.router,
            )
            .is_err()
        );
        assert!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &missing,
                &runtime.router,
            )
            .is_err()
        );
        assert!(
            repair_advice(&plan.home, &plan.repository_uuid, plan.uid)
                .unwrap()
                .evidence
                .iter()
                .any(|line| line.contains("no longer installed"))
        );
        // The unit no longer matches the plan's rendered unit.
        fs::remove_file(&stale_plan.unit_path).unwrap();
        fs::write(&stale_plan.unit_path, b"<plist>edited</plist>").unwrap();
        fs::set_permissions(&stale_plan.unit_path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                &runtime.router,
            ),
            Err("recorded_plan_or_unit_not_verified")
        );
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| panic!("launchd is not asked about an unverified record"),
            |_| panic!("launchctl is not run for an unverified record"),
        );
        assert_eq!(outcome.outcome, "not_verifiable");
        assert_eq!(
            fs::read(&stale_plan.unit_path).unwrap(),
            b"<plist>edited</plist>"
        );
        assert!(archived_plans(&plan).is_empty());
    }

    /// The fixture's plan as 0.8.251 and earlier rendered it: the same
    /// runtime, a unit without `PATH`.
    fn previous_template_plan(plan: &Plan) -> Plan {
        let mut old = plan.clone();
        old.unit = render_unit_with(plan, UnitTemplate::WithoutPath).unwrap();
        old.digest.clear();
        old.digest = digest(&serde_json::to_vec(&old).unwrap());
        old
    }

    fn runtime_of(plan: &Plan) -> RuntimePair {
        RuntimePair {
            managed_root: plan.managed_root.clone(),
            version_directory: plan.version_directory.clone(),
            runtime_version: plan.runtime_version.clone(),
            runtime_build_identity: plan.runtime_build_identity.clone(),
            router: plan.router.clone(),
            engine: plan.engine.clone(),
            router_sha256: plan.router_sha256.clone(),
            engine_sha256: plan.engine_sha256.clone(),
        }
    }

    fn reinstall(installed: &Plan, next: &Plan) {
        fs::remove_file(installed.directory.join("plan.json")).unwrap();
        fs::remove_file(&installed.unit_path).unwrap();
        install_fixture(next);
    }

    #[test]
    fn a_unit_from_the_previous_template_verifies_and_a_refresh_rerenders_it() {
        let (_temp, plan) = fixture();
        let old = previous_template_plan(&plan);
        assert!(!old.unit.contains("<key>PATH</key>"));
        install_fixture(&old);
        // Ticks, status and refresh all start from `load`: it must verify.
        load(&old.home, &old.repository_uuid).unwrap();
        assert!(unit_template_outdated(&old));
        assert!(!unit_template_outdated(&plan));
        // The same runtime is not "already current" while the unit is old.
        let runtime = runtime_of(&plan);
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded", "{outcome:?}");
        assert_eq!(fs::read(&plan.unit_path).unwrap(), plan.unit.as_bytes());
        let again = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("a current service is left alone"),
        );
        assert_eq!(again.outcome, "already_current", "{again:?}");
    }

    #[test]
    fn a_unit_from_no_known_template_still_never_verifies() {
        let (_temp, plan) = fixture();
        let mut forged = plan.clone();
        forged.unit = plan
            .unit
            .replace(SERVICE_PATH, "/private/tmp/elsewhere:/usr/bin");
        assert_ne!(forged.unit, plan.unit);
        forged.digest.clear();
        forged.digest = digest(&serde_json::to_vec(&forged).unwrap());
        install_fixture(&forged);
        assert!(load(&plan.home, &plan.repository_uuid).is_err());
    }

    #[test]
    fn an_outdated_unit_on_the_current_runtime_is_refreshed_automatically() {
        let (_temp, plan) = fixture();
        let old = previous_template_plan(&plan);
        install_fixture(&old);
        let bundle = plan
            .version_directory
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        select_current(&plan, bundle);
        let proof = |running: &Path| {
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                running,
            )
        };
        proof(&plan.router).unwrap();
        let schedule = || {
            let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
            schedule_refresh_with(
                &record,
                record_binding(&record),
                plan.uid,
                || Ok(plan.router.clone()),
                1_800_000_000_000,
                |_| Ok(()),
            )
        };
        assert!(
            matches!(schedule(), ServiceCheck::Refresh(ScheduledRefresh::Started)),
            "an outdated unit on the current runtime schedules a refresh"
        );
        // Once re-rendered, the current runtime has nothing left to do.
        reinstall(&old, &plan);
        assert_eq!(proof(&plan.router), Err("recorded_runtime_current"));
        assert!(matches!(schedule(), ServiceCheck::BindingCurrent));
    }

    /// Point the fixture installation's `current` selector at `bundle`.
    fn select_current(plan: &Plan, bundle: &str) {
        let link = plan.managed_root.join("current");
        match fs::symlink_metadata(&link) {
            Ok(_) => fs::remove_file(&link).unwrap(),
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
        }
        std::os::unix::fs::symlink(PathBuf::from("versions").join(bundle), &link).unwrap();
    }

    #[test]
    fn update_refresh_rebinds_a_service_bound_to_the_bundle_kept_as_previous() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let fresh = refreshed_plan(&plan, &runtime);
        // The update selected v0.8.51 as `current` and kept v0.8.50 as
        // `previous`: the bundle stays, but ticks refuse a runtime that is
        // not the current selection, so the service is rebound now.
        let report = refresh_for_update_with(
            &plan.home,
            plan.uid,
            &plan.managed_root,
            std::ffi::OsStr::new("v0.8.51-test"),
            || Ok(runtime.clone()),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(report.outcomes.len(), 1);
        assert_eq!(report.outcomes[0].outcome, "refreshed_not_loaded");
        assert!(report.protected_bundles.is_empty());
        assert_eq!(
            fs::read(plan.directory.join("plan.json")).unwrap(),
            serde_json::to_vec(&fresh).unwrap()
        );
        assert!(
            plan.router.exists(),
            "the previous bundle itself is untouched"
        );
    }

    #[test]
    fn update_refresh_candidates_are_every_other_or_missing_bundle() {
        let a = std::ffi::OsStr::new("v0.8.51-a");
        let b = std::ffi::OsStr::new("v0.8.50-b");
        assert!(!needs_update_refresh(a, a, true));
        assert!(needs_update_refresh(a, a, false));
        assert!(needs_update_refresh(b, a, true));
        assert!(needs_update_refresh(b, a, false));
    }

    #[test]
    fn runtime_binding_follows_the_current_selector() {
        let (_temp, plan) = fixture();
        // No selector: nothing is proven either way.
        assert_eq!(
            runtime_binding(&plan.router, &plan.managed_root),
            RuntimeBinding::Unknown
        );
        select_current(&plan, "v0.8.50-test");
        assert_eq!(
            runtime_binding(&plan.router, &plan.managed_root),
            RuntimeBinding::Current
        );
        assert!(running_is_current_selection(
            &plan.router,
            &plan.managed_root
        ));
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        assert_eq!(
            runtime_binding(&plan.router, &plan.managed_root),
            RuntimeBinding::Stale
        );
        assert!(!running_is_current_selection(
            &plan.router,
            &plan.managed_root
        ));
        assert!(running_is_current_selection(
            &runtime.router,
            &plan.managed_root
        ));
        fs::remove_file(&plan.router).unwrap();
        assert_eq!(
            runtime_binding(&plan.router, &plan.managed_root),
            RuntimeBinding::Gone
        );
        assert!(RuntimeBinding::Gone.needs_refresh());
        assert!(RuntimeBinding::Stale.needs_refresh());
        assert!(!RuntimeBinding::Current.needs_refresh());
        assert!(!RuntimeBinding::Unknown.needs_refresh());
    }

    #[test]
    fn a_stale_binding_is_advised_and_refreshed_only_from_the_current_runtime() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.50-test");
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
        assert_eq!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                &plan.router,
            ),
            Err("recorded_runtime_current")
        );
        // The update selected a newer pair; the bound one stays installed.
        select_current(&plan, "v0.8.51-test");
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-runtime-stale");
        assert_eq!(advice.commands[0], REFRESH_COMMAND);
        assert!(advice.evidence[0].contains("0.8.50"));
        automatic_refresh_proof(
            &plan.home,
            &plan.repository_uuid,
            &plan.repository_uuid,
            &plan.repository,
            &runtime.router,
        )
        .unwrap();
        assert_eq!(
            automatic_refresh_proof(
                &plan.home,
                &plan.repository_uuid,
                &plan.repository_uuid,
                &plan.repository,
                &plan.router,
            ),
            Err("running_runtime_is_not_the_current_selection")
        );
        // `gc service status` names the refresh until it lands.
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Unknown)
        })
        .unwrap();
        assert_eq!(status["runtime_binding"], "stale");
        assert_eq!(status["next_action"], REFRESH_COMMAND);
        // An unknown launchd answer changes nothing and the advice stays.
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::Unknown),
            |_| panic!("nothing is run without launchd's answer"),
        );
        assert_eq!(outcome.outcome, "label_state_unknown");
        assert_unchanged(&plan);
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_some());
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::Loaded),
            |_| Ok(Observation::Success),
        );
        assert_eq!(outcome.outcome, "refreshed_and_reloaded");
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
        let fresh = refreshed_plan(&plan, &runtime);
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        assert_eq!(status["plan_digest"], fresh.digest);
        assert_eq!(status["runtime_binding"], "current");
    }

    /// A job launchd reports not loaded whose newest acknowledged control
    /// (here archived by a refresh, behind a newer refused one) left it
    /// loaded gets the exact activation as its next action; a loaded
    /// observation, no acknowledged control, or an acknowledged deactivation
    /// gets none, and a needed refresh is named first. Status only observes.
    #[test]
    fn an_unloaded_service_meant_to_be_loaded_names_its_activation() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let activate = format!(
            "aethyme broker gc service activate --confirm {}",
            plan.digest
        );
        let next = |not_loaded: bool| {
            status_next_action(
                false,
                not_loaded,
                || last_acknowledged_scheduler_state(&plan),
                &plan.digest,
            )
        };
        assert_eq!(last_acknowledged_scheduler_state(&plan), None);
        assert_eq!(next(true), None, "no acknowledged control");
        let receipt = |directory: &Path,
                       generation: &str,
                       action: &str,
                       state: &str,
                       result: &str,
                       at: u64| {
            fs::create_dir_all(directory).unwrap();
            write_private(
                &directory.join("control.json"),
                &serde_json::to_vec(&ControlReceipt {
                    schema: CONTROL_SCHEMA.into(),
                    plan_digest: plan.digest.clone(),
                    generation: generation.into(),
                    action: action.into(),
                    scheduler_state: state.into(),
                    operation_result: result.into(),
                    observed_at_unix_ms: at,
                })
                .unwrap(),
            );
        };
        let archives = plan.directory.join(RECORD_ARCHIVE_DIRECTORY);
        let older = "e".repeat(64);
        receipt(
            &archives.join("1000"),
            &older,
            "activate",
            "loaded",
            "acknowledged",
            1_000,
        );
        receipt(
            &archives.join("2000"),
            &older,
            "refresh",
            "unknown",
            "refused",
            2_000,
        );
        assert_eq!(next(true), Some(activate.clone()));
        assert_eq!(next(false), None, "launchd has it loaded");
        assert_eq!(
            status_next_action(true, true, || Some("loaded".into()), &plan.digest),
            Some(REFRESH_COMMAND.to_string()),
            "a needed refresh comes first"
        );
        // Through `status`: launchd is only asked to print the label.
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |args| {
            assert_eq!(args[0], "print", "status only observes");
            Ok(Observation::Refused)
        })
        .unwrap();
        assert!(status["next_action"].is_string(), "{status}");
        receipt(
            &plan.directory,
            &plan.generation,
            "deactivate",
            "unloaded",
            "acknowledged",
            3_000,
        );
        assert_eq!(next(true), None, "deactivated on purpose");
    }

    #[test]
    fn refusing_ticks_are_advised_until_a_pass_finishes() {
        assert!(tick_refusing(Some(2), Some(1)));
        assert!(tick_refusing(Some(2), None));
        assert!(!tick_refusing(Some(1), Some(1)));
        assert!(!tick_refusing(Some(1), Some(2)));
        assert!(!tick_refusing(None, Some(2)));
        assert!(!tick_refusing(None, None));
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_private(
            &plan.directory.join("last-error.json"),
            &serde_json::to_vec(&json!({
                "schema": ERROR_SCHEMA,
                "repository_uuid": plan.repository_uuid,
                "generation": plan.generation,
                "observed_at_unix_ms": 2_000,
                "error": "managed GC tick preflight refused: fixture",
            }))
            .unwrap(),
        );
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-ticks-refusing");
        assert_eq!(advice.commands[0], REFRESH_COMMAND);
        assert!(advice.evidence.iter().any(|line| line.contains("fixture")));
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        assert_eq!(status["next_action"], REFRESH_COMMAND);
        // A pass that finished after the error clears it.
        write_private(
            &plan.receipt_path,
            &serde_json::to_vec(&json!({
                "schema": RECEIPT_SCHEMA,
                "repository_uuid": plan.repository_uuid,
                "generation": plan.generation,
                "started_at_unix_ms": 2_500,
                "finished_at_unix_ms": 3_000,
                "outcome": "sweep_complete",
                "directories_reclaimed": 0,
                "budget_ms": 1,
                "disk_pressured": false,
                "legacy_unscoped_state": "clear",
                "error": null,
            }))
            .unwrap(),
        );
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
    }

    #[test]
    fn status_starts_one_background_refresh_with_backoff_from_the_current_runtime() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        let record = || read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let never = |_: &Path| -> io::Result<()> { panic!("no refresh is started") };
        let router = || -> Result<PathBuf, ServiceCheck> { Ok(runtime.router.clone()) };
        // No selector, or a current binding: nothing, and the running
        // executable is not even asked for.
        let unasked = || -> Result<PathBuf, ServiceCheck> { panic!("current_exe is not needed") };
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                unasked,
                1,
                never
            ),
            ServiceCheck::BindingUnknown
        );
        select_current(&plan, "v0.8.50-test");
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                unasked,
                1,
                never
            ),
            ServiceCheck::BindingCurrent
        );
        select_current(&plan, "v0.8.51-test");
        // Stale, but the caller is not the current runtime: nothing.
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                || Ok::<_, ServiceCheck>(plan.router.clone()),
                1,
                never
            ),
            ServiceCheck::NotCurrentRouter
        );
        // Another caller holding the claim decides: this one starts nothing.
        let now = 10_000_000;
        {
            let _held = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)
                .unwrap();
            assert_eq!(
                schedule_refresh_with(
                    &record(),
                    record_binding(&record()),
                    plan.uid,
                    router,
                    now,
                    never
                ),
                ServiceCheck::Refresh(ScheduledRefresh::Contended)
            );
        }
        let mut started = Vec::new();
        let scheduled = schedule_refresh_with(
            &record(),
            record_binding(&record()),
            plan.uid,
            router,
            now,
            |running| {
                started.push(running.to_path_buf());
                Ok(())
            },
        );
        assert_eq!(scheduled, ServiceCheck::Refresh(ScheduledRefresh::Started));
        assert_eq!(started, vec![runtime.router.clone()]);
        let receipt =
            read_bounded_json(&plan.directory.join(SCHEDULED_REFRESH_RECEIPT), plan.uid).unwrap();
        assert_eq!(receipt["observed_at_unix_ms"], now);
        assert_eq!(receipt["attempts"], 1);
        assert_eq!(receipt["current_bundle"], "v0.8.51-test");
        // The callers that lost the race see the receipt under the claim.
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                now + 1,
                never
            ),
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        // The first attempt left it stale: the second waits 15 minutes, the
        // third 30.
        let interval = SERVICE_INTERVAL_SECONDS * 1000;
        let ok = |_: &Path| -> io::Result<()> { Ok(()) };
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                now + interval - 1,
                never
            ),
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        let second = now + interval;
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                second,
                ok
            ),
            ServiceCheck::Refresh(ScheduledRefresh::Started)
        );
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                second + 2 * interval - 1,
                never
            ),
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        let third = second + 2 * interval;
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                third,
                ok
            ),
            ServiceCheck::Refresh(ScheduledRefresh::Started)
        );
        let receipt =
            read_bounded_json(&plan.directory.join(SCHEDULED_REFRESH_RECEIPT), plan.uid).unwrap();
        assert_eq!(receipt["attempts"], 3);
        // A new current bundle resets the backoff.
        let newest = plan.managed_root.join("versions/v0.8.52-test");
        fs::create_dir_all(&newest).unwrap();
        fs::write(newest.join("aethyme"), b"newest router fixture").unwrap();
        select_current(&plan, "v0.8.52-test");
        let newest_router = || -> Result<PathBuf, ServiceCheck> { Ok(newest.join("aethyme")) };
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                newest_router,
                third + 1,
                |_| Err(io::Error::other("spawn refused"))
            ),
            ServiceCheck::Refresh(ScheduledRefresh::StartFailed)
        );
        let receipt =
            read_bounded_json(&plan.directory.join(SCHEDULED_REFRESH_RECEIPT), plan.uid).unwrap();
        assert_eq!(receipt["attempts"], 1);
        assert_eq!(receipt["current_bundle"], "v0.8.52-test");
        for outcome in [
            ScheduledRefresh::Started,
            ScheduledRefresh::BackingOff,
            ScheduledRefresh::Contended,
            ScheduledRefresh::ReceiptUnwritable,
            ScheduledRefresh::StartFailed,
        ] {
            assert!(!outcome.describe().is_empty());
        }
        assert_unchanged(&plan);
    }

    /// The counts `phase_telemetry` accumulated, by name.
    fn counted(
        recorder: &crate::phase_telemetry::Recorder,
    ) -> std::collections::BTreeMap<String, u64> {
        recorder.totals().1
    }

    #[test]
    fn every_status_look_counts_exactly_one_outcome() {
        let (_temp, plan) = fixture();
        let never = |_: &Path| -> io::Result<()> { panic!("no refresh is started") };
        let unasked = || -> Result<PathBuf, ServiceCheck> { panic!("current_exe is not needed") };
        let look = |running: &dyn Fn() -> Result<PathBuf, ServiceCheck>,
                    start: &dyn Fn(&Path) -> io::Result<()>| {
            let recorder = crate::phase_telemetry::Recorder::default();
            let (check, advice) = {
                let _installed = crate::phase_telemetry::install(recorder.clone());
                status_service_check(
                    &plan.home,
                    &plan.repository_uuid,
                    plan.uid,
                    running,
                    10_000_000,
                    start,
                    true,
                )
            };
            let counts = counted(&recorder);
            let outcomes: Vec<_> = counts
                .keys()
                .filter(|name| {
                    name.starts_with("gc_service_status_")
                        || name.starts_with("gc_service_refresh_")
                })
                .filter(|name| name.as_str() != "gc_service_refresh_schedule")
                .cloned()
                .collect();
            assert_eq!(outcomes, vec![check.counter().to_string()], "{counts:?}");
            assert_eq!(counts[check.counter()], 1);
            (check, advice)
        };
        // Nothing recorded: not installed, and the decision is still counted.
        assert_eq!(look(&unasked, &never).0, ServiceCheck::NotInstalled);
        install_fixture(&plan);
        // No selector: the binding proves nothing.
        assert_eq!(look(&unasked, &never).0, ServiceCheck::BindingUnknown);
        select_current(&plan, "v0.8.50-test");
        assert_eq!(look(&unasked, &never), (ServiceCheck::BindingCurrent, None));
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        // Stale: the running executable decides, and a reason it cannot be
        // asked is that look's outcome.
        for blocked in [
            ServiceCheck::Latched,
            ServiceCheck::Sandboxed,
            ServiceCheck::RunningUnknown,
            ServiceCheck::ReadOnly,
        ] {
            let (check, advice) = look(
                &move || -> Result<PathBuf, ServiceCheck> { Err(blocked) },
                &never,
            );
            assert_eq!(check, blocked);
            assert_eq!(advice.unwrap().id, "storage.gc-service-runtime-stale");
        }
        let previous = plan.router.clone();
        assert_eq!(
            look(
                &move || -> Result<PathBuf, ServiceCheck> { Ok(previous.clone()) },
                &never
            )
            .0,
            ServiceCheck::NotCurrentRouter
        );
        let current = runtime.router.clone();
        let (check, advice) = look(
            &move || -> Result<PathBuf, ServiceCheck> { Ok(current.clone()) },
            &|_: &Path| -> io::Result<()> { Ok(()) },
        );
        assert_eq!(check, ServiceCheck::Refresh(ScheduledRefresh::Started));
        let advice = advice.unwrap();
        assert_eq!(advice.id, "storage.gc-service-runtime-stale");
        assert!(
            advice
                .evidence
                .iter()
                .any(|line| line == ScheduledRefresh::Started.describe())
        );
        let current = runtime.router.clone();
        assert_eq!(
            look(
                &move || -> Result<PathBuf, ServiceCheck> { Ok(current.clone()) },
                &never
            )
            .0,
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        // A plan without its unit file is not rebound by `broker status`.
        fs::remove_file(&plan.unit_path).unwrap();
        let (check, advice) = look(&unasked, &never);
        assert_eq!(check, ServiceCheck::RecordIncomplete);
        assert_eq!(advice.unwrap().id, "storage.gc-service-unit-missing");
        // A service path that is not a directory cannot be read at all.
        fs::remove_dir_all(&plan.directory).unwrap();
        fs::write(&plan.directory, b"not a directory").unwrap();
        assert_eq!(
            look(&unasked, &never),
            (ServiceCheck::RecordUnreadable, None)
        );
    }

    /// The session view hashes its advice into `--since-revision` tokens: a
    /// tick blocked for hours must not change it every minute, and neither
    /// may what each look did about the stale binding.
    #[test]
    fn advice_for_a_revisioned_view_is_stable_across_looks() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        let now = now_unix_ms().unwrap();
        write_private(
            &plan.directory.join(TICK_STARTED_RECEIPT),
            &serde_json::to_vec(&json!({
                "schema": STARTED_SCHEMA,
                "repository_uuid": plan.repository_uuid,
                "generation": plan.generation,
                "pid": std::process::id(),
                "started_at_unix_ms": now - TICK_BLOCKED_AFTER_MS - 120_000,
            }))
            .unwrap(),
        );
        let look = |at: u64, outcome_evidence: bool| {
            let current = runtime.router.clone();
            status_service_check(
                &plan.home,
                &plan.repository_uuid,
                plan.uid,
                move || -> Result<PathBuf, ServiceCheck> { Ok(current) },
                at,
                |_: &Path| -> io::Result<()> { Ok(()) },
                outcome_evidence,
            )
        };
        let (first_check, first) = look(now, false);
        let (second_check, second) = look(now + 60_000, false);
        // The looks did different things (started, then backing off) ...
        assert_eq!(
            first_check,
            ServiceCheck::Refresh(ScheduledRefresh::Started)
        );
        assert_eq!(
            second_check,
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
        );
        // ... and a minute passed, yet the advice is the same bytes.
        let first = first.unwrap();
        assert_eq!(first.id, "storage.gc-service-tick-blocked");
        assert_eq!(Some(first.clone()), second);
        assert!(
            !first
                .evidence
                .iter()
                .any(|line| line.contains("minutes ago"))
        );
        // The full form still says what this look did.
        let (_, full) = look(now + 120_000, true);
        assert!(
            full.unwrap()
                .evidence
                .iter()
                .any(|line| line == ScheduledRefresh::BackingOff.describe())
        );
    }

    #[test]
    fn service_check_counters_are_distinct_fixed_names() {
        let all = [
            ServiceCheck::IdentityUnavailable,
            ServiceCheck::RecordUnreadable,
            ServiceCheck::NotInstalled,
            ServiceCheck::RecordIncomplete,
            ServiceCheck::BindingCurrent,
            ServiceCheck::BindingUnknown,
            ServiceCheck::Latched,
            ServiceCheck::Sandboxed,
            ServiceCheck::RunningUnknown,
            ServiceCheck::ReadOnly,
            ServiceCheck::NotCurrentRouter,
            ServiceCheck::Refresh(ScheduledRefresh::Started),
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff),
            ServiceCheck::Refresh(ScheduledRefresh::Contended),
            ServiceCheck::Refresh(ScheduledRefresh::LockUnavailable),
            ServiceCheck::Refresh(ScheduledRefresh::ReceiptUnwritable),
            ServiceCheck::Refresh(ScheduledRefresh::StartFailed),
        ];
        let names: std::collections::BTreeSet<_> = all.iter().map(|c| c.counter()).collect();
        assert_eq!(names.len(), all.len());
        for name in names {
            assert!(name.starts_with("gc_service_"), "{name}");
            assert!(
                name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{name}"
            );
        }
        // A lock this process cannot open is counted and said nowhere.
        assert_eq!(
            ServiceCheck::Refresh(ScheduledRefresh::LockUnavailable).evidence(),
            None
        );
        assert_eq!(ServiceCheck::NotCurrentRouter.evidence(), None);
        assert!(
            ServiceCheck::Refresh(ScheduledRefresh::BackingOff)
                .evidence()
                .is_some()
        );
    }

    /// The installation as a person's shell reaches it: a link on PATH to
    /// `<managed>/current/aethyme`, `current` a relative link to the bundle,
    /// and the installation itself reached through a directory alias.
    #[test]
    fn the_running_router_is_compared_through_links_both_ways() {
        let (temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        let root = &plan.managed_root;
        let bin = temp.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        // PATH link -> `current/aethyme` (unresolved through `current`).
        let on_path = bin.join("aethyme");
        std::os::unix::fs::symlink(root.join("current").join("aethyme"), &on_path).unwrap();
        // A relative PATH link, as `ln -s ../install/...` makes it.
        let relative = bin.join("aethyme-relative");
        std::os::unix::fs::symlink(
            PathBuf::from("../install/.aethyme-managed/current/aethyme"),
            &relative,
        )
        .unwrap();
        // The installation reached through a directory alias.
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(temp.path().join("install"), &alias).unwrap();
        let aliased_root = alias.join(".aethyme-managed");
        // A link that names the bundle kept as previous.
        let to_previous = bin.join("aethyme-previous");
        std::os::unix::fs::symlink(&plan.router, &to_previous).unwrap();
        let dangling = bin.join("aethyme-dangling");
        std::os::unix::fs::symlink(root.join("versions/v0.8.99-test/aethyme"), &dangling).unwrap();

        for running in [
            on_path.clone(),
            relative.clone(),
            root.join("current").join("aethyme"),
            runtime.router.clone(),
            aliased_root.join("current").join("aethyme"),
            aliased_root.join("versions/v0.8.51-test/aethyme"),
        ] {
            assert!(
                running_is_current_selection(&running, root),
                "{}",
                running.display()
            );
            assert!(
                running_is_current_selection(&running, &aliased_root),
                "{}",
                running.display()
            );
        }
        for running in [to_previous, dangling, plan.router.clone(), root.clone()] {
            assert!(
                !running_is_current_selection(&running, root),
                "{}",
                running.display()
            );
        }
        // The recorded side through links too: a router recorded through the
        // alias is the same file, so the binding classifies by file identity.
        assert_eq!(
            runtime_binding(&aliased_root.join("versions/v0.8.51-test/aethyme"), root),
            RuntimeBinding::Current
        );
        assert_eq!(
            runtime_binding(&plan.router, &aliased_root),
            RuntimeBinding::Stale
        );
        // `broker status` run through the PATH link schedules the refresh and
        // starts it with the path it was given.
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let mut started = Vec::new();
        let check = schedule_refresh_with(
            &record,
            record_binding(&record),
            plan.uid,
            || Ok::<_, ServiceCheck>(on_path.clone()),
            10_000_000,
            |running| {
                started.push(running.to_path_buf());
                Ok(())
            },
        );
        assert_eq!(check, ServiceCheck::Refresh(ScheduledRefresh::Started));
        assert_eq!(started, vec![on_path]);
    }

    #[test]
    fn scheduled_refresh_backoff_doubles_to_six_hours() {
        let interval = SERVICE_INTERVAL_SECONDS * 1000;
        assert_eq!(scheduled_refresh_backoff_ms(0), interval);
        assert_eq!(scheduled_refresh_backoff_ms(1), 2 * interval);
        assert_eq!(scheduled_refresh_backoff_ms(4), 16 * interval);
        assert_eq!(
            scheduled_refresh_backoff_ms(5),
            SCHEDULED_REFRESH_MAX_BACKOFF_MS
        );
        assert_eq!(
            scheduled_refresh_backoff_ms(u64::MAX),
            SCHEDULED_REFRESH_MAX_BACKOFF_MS
        );
    }

    #[test]
    fn plan_replaced_during_a_failed_open_records_no_foreign_pass() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let bytes = serde_json::to_vec(&plan).unwrap();
        // The tick released its claim for the open; a refresh published a
        // new generation meanwhile; then the open failed.
        let runtime = newer_runtime(&plan);
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded");
        let claim = record_open_failure_with(&plan, 1, "broker open failed: fixture", || {
            reverify_claim(&plan, &bytes, Duration::ZERO, |_| Ok(()))
        })
        .unwrap();
        assert!(claim.is_none());
        assert!(
            !plan.receipt_path.exists(),
            "no last pass of the old generation"
        );
        let error = read_bounded_json(&plan.directory.join("last-error.json"), plan.uid).unwrap();
        assert!(error["error"].as_str().unwrap().contains("plan changed"));
        let fresh = refreshed_plan(&plan, &runtime);
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        assert_eq!(status["plan_digest"], fresh.digest);
        // Unchanged plan: recorded as this generation's pass, claim held.
        let fresh_bytes = serde_json::to_vec(&fresh).unwrap();
        let claim = record_open_failure_with(&fresh, 1, "broker open failed: fixture", || {
            reverify_claim(&fresh, &fresh_bytes, Duration::ZERO, |_| Ok(()))
        })
        .unwrap();
        assert!(claim.is_some());
        assert_eq!(read_last_pass(&fresh).unwrap().unwrap().outcome, "error");
    }

    #[test]
    fn another_generations_last_pass_reads_as_none_and_is_overwritten() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let mut other = plan.clone();
        other.generation = "f".repeat(64);
        write_last_pass(&other, 1, None, Some("old generation")).unwrap();
        assert!(read_last_pass(&plan).unwrap().is_none());
        control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        write_last_pass(&plan, 2, None, Some("this generation")).unwrap();
        let receipt = read_last_pass(&plan).unwrap().unwrap();
        assert_eq!(receipt.generation, plan.generation);
        // Another service's receipt is still refused.
        let mut foreign = plan.clone();
        foreign.repository_uuid = "00000000-0000-4000-8000-000000000000".into();
        assert!(read_last_pass(&foreign).is_err());
    }

    #[test]
    fn a_deactivated_service_never_reports_a_blocked_tick() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_tick_started(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            None,
            4242,
            None,
        )
        .unwrap();
        write_control(
            &plan,
            &ControlReceipt {
                schema: CONTROL_SCHEMA.to_string(),
                plan_digest: plan.digest.clone(),
                generation: plan.generation.clone(),
                action: "deactivate".to_string(),
                scheduler_state: "unloaded".to_string(),
                operation_result: "acknowledged".to_string(),
                observed_at_unix_ms: 1,
            },
        )
        .unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let later = now_unix_ms().unwrap() + TICK_BLOCKED_AFTER_MS + 60_000;
        assert!(blocked_tick_advice(&record, plan.uid, later, |_, _| TickProcess::Alive).is_none());
        // A pid that cannot be signalled, and no start time to look up in the
        // native listing, is unverified: never blocked, never ended.
        assert_eq!(tick_process(0, None), TickProcess::Unverified);
    }

    #[test]
    fn a_tick_that_never_answers_is_reported_as_blocked() {
        let interval = TICK_BLOCKED_AFTER_MS;
        assert!(tick_unanswered(10, None, None, 10 + interval));
        assert!(!tick_unanswered(10, None, None, 10 + interval - 1));
        assert!(!tick_unanswered(10, Some(10), None, 10 + interval));
        assert!(!tick_unanswered(10, None, Some(11), 10 + interval));
        assert!(tick_unanswered(10, Some(9), Some(9), 10 + interval));
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        // The uuid comes from the environment: it must name an installed namespace.
        assert!(write_tick_started(&plan.home, "../escape", plan.uid, None, 1, None).is_err());
        let other = "00000000-0000-4000-8000-000000000000";
        assert!(write_tick_started(&plan.home, other, plan.uid, None, 1, None).is_err());
        assert!(!expected_directory(&plan.home, other).exists());
        write_tick_started(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Some(&plan.generation),
            4242,
            Some(77_000),
        )
        .unwrap();
        let receipt =
            read_bounded_json(&plan.directory.join(TICK_STARTED_RECEIPT), plan.uid).unwrap();
        assert_eq!(receipt["schema"], STARTED_SCHEMA);
        assert_eq!(receipt["pid"], 4242);
        let started = receipt["started_at_unix_ms"].as_u64().unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        // Young, it is a running tick: nothing to say.
        assert!(
            blocked_tick_advice(&record, plan.uid, started + 1, |_, _| TickProcess::Alive)
                .is_none()
        );
        let later = started + interval + 60_000;
        let advice = blocked_tick_advice(&record, plan.uid, later, |pid, process_started| {
            assert_eq!(process_started, Some(77_000));
            assert_eq!(pid, 4242);
            TickProcess::Alive
        })
        .unwrap();
        assert_eq!(advice.id, "storage.gc-service-tick-blocked");
        assert!(advice.reason.contains("privacy consent"));
        assert!(
            advice
                .evidence
                .iter()
                .any(|line| line.contains("Privacy & Security"))
        );
        // A process known to be gone is not blocked, and not advised.
        assert!(blocked_tick_advice(&record, plan.uid, later, |_, _| TickProcess::Gone).is_none());
        let ended =
            unanswered_tick(&plan.directory, plan.uid, later, |_, _| TickProcess::Gone).unwrap();
        assert_eq!(ended.describe(later)["state"], "tick_ended_without_receipt");
        assert!(ended.describe(later)["person_action"].is_null());
        let blocked =
            unanswered_tick(&plan.directory, plan.uid, later, |_, _| TickProcess::Alive).unwrap();
        let described = blocked.describe(later);
        assert_eq!(described["state"], "tick_blocked");
        assert_eq!(
            described["minutes_since_start"],
            (interval + 60_000) / 60_000
        );
        assert_eq!(described["person_action"], TICK_BLOCKED_ACTION);
        // An error written after the start answers it.
        write_private(
            &plan.directory.join("last-error.json"),
            &serde_json::to_vec(&json!({
                "schema": ERROR_SCHEMA,
                "observed_at_unix_ms": started + 5,
                "error": "fixture",
            }))
            .unwrap(),
        );
        assert!(
            unanswered_tick(&plan.directory, plan.uid, later, |_, _| TickProcess::Alive).is_none()
        );
        // This process exists; a pid that cannot exist does not.
        assert_eq!(signal_probe(std::process::id()), SignalAnswer::Exists);
        assert_eq!(signal_probe(0), SignalAnswer::Unanswered);
        assert_eq!(signal_probe(u32::MAX), SignalAnswer::Unanswered);
        assert_eq!(
            signal_probe(u32::try_from(i32::MAX).unwrap()),
            SignalAnswer::NoSuchProcess
        );
    }

    #[test]
    fn status_reports_a_blocked_tick_and_a_refresh_archives_its_receipt() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let long_ago = now_unix_ms().unwrap() - TICK_BLOCKED_AFTER_MS - 120_000;
        write_private(
            &plan.directory.join(TICK_STARTED_RECEIPT),
            &serde_json::to_vec(&json!({
                "schema": STARTED_SCHEMA,
                "repository_uuid": plan.repository_uuid,
                "generation": plan.generation,
                "pid": std::process::id(),
                "started_at_unix_ms": long_ago,
            }))
            .unwrap(),
        );
        let status = control_with(&plan.home, &plan.repository_uuid, "status", None, |_| {
            Ok(Observation::Success)
        })
        .unwrap();
        assert_eq!(status["unanswered_tick"]["state"], "tick_blocked");
        assert_eq!(status["tick_started"]["started_at_unix_ms"], long_ago);
        let advice = repair_advice(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        assert_eq!(advice.id, "storage.gc-service-tick-blocked");
        // A refresh archives the started receipt with the other receipts.
        let runtime = newer_runtime(&plan);
        let outcome = refresh_record_with(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Ok(&runtime),
            |_, _| Ok(LabelState::NotLoaded),
            |_| panic!("an unloaded service is never bootstrapped by a refresh"),
        );
        assert_eq!(outcome.outcome, "refreshed_not_loaded");
        assert!(!plan.directory.join(TICK_STARTED_RECEIPT).exists());
        assert!(
            outcome
                .archived_to
                .unwrap()
                .join(TICK_STARTED_RECEIPT)
                .is_file()
        );
        assert!(repair_advice(&plan.home, &plan.repository_uuid, plan.uid).is_none());
    }

    #[test]
    fn an_unanswered_signal_lets_the_native_table_decide_or_reports_unverified() {
        use SignalAnswer::*;
        let never = |_: i64| -> Option<bool> { panic!("the table is not needed") };
        assert_eq!(
            decide_tick_process(NoSuchProcess, Some(1), never),
            TickProcess::Gone
        );
        // EPERM: the table decides.
        assert_eq!(
            decide_tick_process(Unanswered, Some(1), |_| Some(false)),
            TickProcess::Alive
        );
        assert_eq!(
            decide_tick_process(Unanswered, Some(1), |_| Some(true)),
            TickProcess::Gone
        );
        // Neither can answer: unverified, never blocked or ended.
        assert_eq!(
            decide_tick_process(Unanswered, Some(1), |_| None),
            TickProcess::Unverified
        );
        assert_eq!(
            decide_tick_process(Unanswered, None, never),
            TickProcess::Unverified
        );
        // The pid exists: a reused pid is caught by the table, else alive.
        assert_eq!(
            decide_tick_process(Exists, Some(1), |_| Some(true)),
            TickProcess::Gone
        );
        assert_eq!(
            decide_tick_process(Exists, Some(1), |_| None),
            TickProcess::Alive
        );
        assert_eq!(decide_tick_process(Exists, None, never), TickProcess::Alive);
        // The native-only listing never falls back to a child: off macOS it
        // has no source at all.
        #[cfg(not(target_os = "macos"))]
        assert!(crate::session_holder::ProcessTable::observe_native().is_none());
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_tick_started(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            None,
            4242,
            Some(1),
        )
        .unwrap();
        let record = read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let later = now_unix_ms().unwrap() + TICK_BLOCKED_AFTER_MS + 60_000;
        let advice =
            blocked_tick_advice(&record, plan.uid, later, |_, _| TickProcess::Unverified).unwrap();
        assert_eq!(advice.id, "storage.gc-service-tick-unverified");
        assert!(advice.reason.contains("could not be checked"));
        let tick = unanswered_tick(&plan.directory, plan.uid, later, |_, _| {
            TickProcess::Unverified
        })
        .unwrap();
        let described = tick.describe(later);
        assert_eq!(described["state"], "tick_unverified");
        assert_eq!(described["process"], "unverified");
        assert_eq!(described["person_action"], TICK_UNVERIFIED_ACTION);
    }

    #[test]
    fn a_scheduled_refresh_receipt_from_the_future_has_expired() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        let runtime = newer_runtime(&plan);
        select_current(&plan, "v0.8.51-test");
        let record = || read_record(&plan.home, &plan.repository_uuid, plan.uid).unwrap();
        let router = || -> Result<PathBuf, ServiceCheck> { Ok(runtime.router.clone()) };
        let now = 10_000_000;
        for name in [SCHEDULED_REFRESH_RECEIPT, "last-refresh.json"] {
            write_private(
                &plan.directory.join(name),
                &serde_json::to_vec(&json!({
                    "observed_at_unix_ms": now + 3_600_000,
                    "current_bundle": "v0.8.51-test",
                    "attempts": 1,
                }))
                .unwrap(),
            );
        }
        assert_eq!(
            schedule_refresh_with(
                &record(),
                record_binding(&record()),
                plan.uid,
                router,
                now,
                |_| Ok(())
            ),
            ServiceCheck::Refresh(ScheduledRefresh::Started)
        );
    }

    #[test]
    fn a_refused_tick_leaves_a_bounded_last_error() {
        let (_temp, plan) = fixture();
        install_fixture(&plan);
        write_tick_failure(
            &plan.home,
            &plan.repository_uuid,
            plan.uid,
            Some("not-a-digest"),
            &"x".repeat(32_768),
        )
        .unwrap();
        let path = plan.directory.join("last-error.json");
        assert!(fs::metadata(&path).unwrap().len() <= MAX_RECEIPT_BYTES as u64);
        let receipt = read_bounded_json(&path, plan.uid).unwrap();
        assert_eq!(receipt["schema"], ERROR_SCHEMA);
        assert!(receipt["generation"].is_null());
        assert_eq!(receipt["error"].as_str().unwrap().len(), 256);
        // The uuid comes from the environment: it must name a namespace.
        assert!(write_tick_failure(&plan.home, "../escape", plan.uid, None, "error").is_err());
        // An uninstalled repository gets no directory created for it.
        let other = "00000000-0000-4000-8000-000000000000";
        assert!(write_tick_failure(&plan.home, other, plan.uid, None, "error").is_err());
        assert!(!expected_directory(&plan.home, other).exists());
    }

    #[test]
    fn activation_freshness_compares_the_full_produced_plan_bytes() {
        let (_temp, plan) = fixture();
        let bytes = serde_json::to_vec(&plan).unwrap();
        assert!(matches_fresh_generation(&plan, &bytes).unwrap());
        let mut changed_runtime = plan.clone();
        let replacement = if changed_runtime.engine_sha256.starts_with('0') {
            "1"
        } else {
            "0"
        };
        changed_runtime
            .engine_sha256
            .replace_range(0..1, replacement);
        assert!(!matches_fresh_generation(&changed_runtime, &bytes).unwrap());
    }
}
