//! Affected gate runner (Phase 4): `.aethyme/gates.toml` config,
//! glob-triggered selection, cheap-first execution with a tree-hash
//! result cache, and cancellation of runs superseded by newer trees.
//!
//! Config format:
//!
//! ```toml
//! [[gate]]
//! name = "cargo-test"
//! command = "cargo test --workspace"
//! cost = 2                     # ascending = cheaper first (default 0)
//! triggers = ["**/*.rs", "Cargo.toml"]   # empty/missing = always runs
//! cache = true                 # false for gates that read commit metadata
//! resource_ttl_seconds = 300
//!
//! [[gate.resources]]
//! key = "database_port"
//! kind = "tcp_port"
//! start = 55000
//! end = 55999
//! ```
//!
//! Selection policy is deliberately over-selecting: a gate with no
//! triggers matches every diff, and an unparseable glob fails config
//! validation rather than silently never matching.

use crate::clock::epoch_ms;
use crate::git::GitRepo;
use crate::store::BrokerStore;
use crate::types::{GateEnvironment, GateFailureClass, GateStatus, NewGateResult};
use globset::{Glob, GlobSet, GlobSetBuilder};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod affected;
mod affected_progress;
mod all_and_named;
mod artifact_dispatch;
mod artifact_use;
pub(crate) mod bounded_log;
mod build_errors;
mod checked_inventory;
mod checkout_encoding;
mod classification;
mod command;
mod command_run;
mod command_setup;
mod command_types;
mod config_types;
mod context_types;
mod definition;
mod diagnostics;
mod directory_identity;
mod environment_errors;
mod environment_notes;
mod failure_reports;
mod group_signals;
mod heartbeats;
mod host_load;
mod managed_cache;
mod managed_cache_in;
mod manifest;
mod outcome_types;
mod owner_holder;
mod owner_lock_names;
mod owner_lock_try;
mod owner_locks;
mod owner_scope;
mod parse;
mod pid_record;
mod pidfile;
mod pidfile_version;
mod pidfile_write;
mod pre_push;
mod preflight;
mod process_group;
mod process_start;
mod progress;
mod rebuilt_units;
mod repository_key;
mod resource_acquire;
mod resource_runtime;
mod run_captured;
mod run_selections;
mod running;
mod running_evidence;
mod scope;
mod scope_types;
mod selection;
mod signal_target;
mod slot_handoff;
mod storage_probes;
mod storage_refusals;
mod timeout_text;
mod verdict;
mod vitest_summary;
mod wait;
mod witnesses;

#[cfg(test)]
#[cfg(test)]
pub(crate) use affected::run_affected_bounded;
pub(crate) use affected::run_affected_for_submit_in;
pub(crate) use affected::run_affected_in;
pub(crate) use affected::run_early_verification;
pub(crate) use affected_progress::run_affected_bounded_in;
pub(crate) use affected_progress::run_affected_with_progress_in;
pub(crate) use affected_progress::run_all_in;
pub(crate) use all_and_named::run_all_with_progress;
pub(crate) use all_and_named::run_all_with_progress_in;
pub(crate) use all_and_named::run_named;
pub(crate) use all_and_named::run_named_in;
use artifact_use::GateArtifactUseGuard;
use build_errors::command_mentions_cargo;
use build_errors::is_build_failure;
pub(crate) use checked_inventory::CheckedSessionGates;
use checked_inventory::checked_session_gate_inventory_until;
pub(crate) use checkout_encoding::decode_gate_checkout;
pub(crate) use checkout_encoding::encode_gate_checkout;
use classification::GateClassification;
use classification::cached_failure_class;
#[cfg(test)]
use classification::classify_gate_result;
use classification::classify_gate_run;
use command::bounded_gate_diagnostic;
use command::remove_gate_pidfile_after_setup_failure;
use command::run_gate_command;
use command::spawn_gate_command;
use command_run::run_gate_command_inner;
use command_setup::command_completion_is_late;
use command_setup::isolated_broker_db_dir;
use command_setup::require_command_allowance;
use command_types::GateCommandContext;
use command_types::GateCommandOutcome;
use command_types::format_gate_timeout_diagnostic;
pub use config_types::Gate;
pub use config_types::GateConfigError;
pub use config_types::GateScopeDefinition;
pub(crate) use context_types::GateExecutionContext;
use context_types::GateRuntimeContext;
pub(crate) use context_types::GateStorageLocations;
pub use definition::load_gates;
pub(crate) use definition::longest_verification_seconds;
use diagnostics::HostBrokerDatabaseChanged;
use diagnostics::append_gate_diagnostic;
use diagnostics::preserve_failed_gate_log;
use diagnostics::write_gate_diagnostic;
use directory_identity::checked_gate_record_active;
use directory_identity::parse_checked_gate_pid_record;
use directory_identity::same_gate_directory_version;
use environment_errors::contains_environment_error;
use environment_errors::has_environment_error_diagnostic;
use environment_errors::is_environment_error;
use environment_errors::log_contains_any;
use environment_notes::append_gate_log;
use environment_notes::gate_environment_note;
use environment_notes::protected_schema_versions;
use failure_reports::complete_tap_failure;
use failure_reports::is_resource_contention_error;
#[cfg(test)]
use failure_reports::tap_failure_report;
use group_signals::signal_group_and_note;
pub(crate) use group_signals::signal_owned_process_group;
pub(crate) use heartbeats::heartbeat_interval;
pub(crate) use heartbeats::managed_cache_lease_name;
pub(crate) use heartbeats::running_dir;
use host_load::cpu_suffix;
pub(crate) use host_load::load_average_1m;
pub(crate) use host_load::logical_cpu_count;
use managed_cache::prepare_managed_gate_cache;
#[cfg(test)]
use managed_cache::refresh_source_mtimes;
use managed_cache_in::directory_usage;
use managed_cache_in::prepare_managed_gate_cache_in;
use managed_cache_in::sha256_text;
pub use manifest::gate_scope_manifest;
use manifest::gate_scope_manifest_digest;
pub use manifest::gate_scope_manifest_with_graph;
pub use manifest::load_gates_at_commit;
pub use outcome_types::GateResourceProvenance;
pub use outcome_types::GateRunOutcome;
pub use outcome_types::ManagedGateCacheProvenance;
pub use outcome_types::PrePushPlan;
pub use outcome_types::PrePushReport;
pub use outcome_types::PrePushUpdate;
pub use outcome_types::PrePushValidationError;
use outcome_types::observed_host_fault;
use owner_holder::gate_owner_holder_record;
use owner_holder::gate_owner_holder_session;
use owner_holder::read_gate_owner_holder;
use owner_holder::verified_gate_owner_holder_checkout;
use owner_lock_names::OWNER_LOCK_POLL;
use owner_lock_names::describe_owner_lock_holder;
#[cfg(test)]
use owner_lock_names::describe_owner_lock_holder_text;
use owner_lock_names::gate_owner_lock_paths;
#[cfg(test)]
pub(crate) use owner_lock_names::hold_gate_owner_lock_for_tests;
use owner_locks::GateOwnerLocks;
use owner_scope::gate_owner_scope;
use owner_scope::gate_worker_id;
use owner_scope::lock_segment;
use owner_scope::stable_hash;
pub use parse::parse_gates;
pub(crate) use pid_record::GatePidRecord;
use pidfile::open_gate_owner_lock_probe;
use pidfile::read_gate_pidfile_until;
use pidfile::read_gate_pidfile_with_parser_until;
use pidfile_version::GATE_PIDFILE_READ_LIMIT_BYTES;
pub(crate) use pidfile_version::confirmed_absent_until;
pub(crate) use pidfile_version::same_gate_file_version;
pub use pidfile_write::cancel_obsolete_runs;
use pidfile_write::write_gate_pidfile;
pub use pre_push::plan_pre_push;
use preflight::GatePreflightResourceFailure;
use preflight::gate_storage_resource_failure;
use preflight::record_gate_preflight_resource_failure;
use preflight::short_tree_hash;
use preflight::starved_after_start;
pub(crate) use process_group::gate_process_group_absent;
#[cfg(test)]
use process_group::process_group_absent_by;
use process_group::request_resource_stop;
#[cfg(any(target_os = "linux", test))]
#[cfg(test)]
use process_start::linux_stat_start_time;
#[cfg(target_os = "macos")]
pub(crate) use process_start::process_start_time;
#[cfg(target_os = "linux")]
pub(crate) use process_start::process_start_time;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) use process_start::process_start_time;
pub use progress::GateProgressSink;
use progress::StderrGateProgressSink;
use progress::SubmitGateProgressSink;
pub(crate) use rebuilt_units::PRUNED_UNITS_MARKER;
pub(crate) use rebuilt_units::append_pruned_units;
pub(crate) use rebuilt_units::count_units_rebuilt_after_prune;
pub(crate) use repository_key::RepositoryKeySource;
pub(crate) use repository_key::git_origin_fingerprint;
pub(crate) use repository_key::repository_key;
use resource_acquire::GateResourceRefusal;
use resource_acquire::acquire_gate_resources;
use resource_acquire::acquire_gate_resources_within;
use resource_acquire::release_gate_resources;
use resource_runtime::GateResourceRuntime;
use resource_runtime::ManagedGateCacheRuntime;
use run_captured::run_selections_with_profile_capture;
use run_selections::run_selections;
#[cfg(test)]
use run_selections::run_selections_with_admission;
pub(crate) use running::checked_running_session_gates_until;
pub(crate) use running::checked_session_gate_inventory_all_until;
pub(crate) use running::running_session_gates;
pub(crate) use running_evidence::GateWitnessCheckout;
pub(crate) use running_evidence::RunningGateWitness;
pub(crate) use running_evidence::running_gate_evidence;
pub(crate) use running_evidence::running_gate_evidence_until;
pub use scope::evaluate_gate_scope;
pub use scope::evaluate_gate_scope_with_graph;
pub use scope::verify_gate_scope_manifest;
pub use scope_types::GateScopeError;
pub use scope_types::GateScopeEvaluation;
pub use scope_types::GateScopeManifest;
pub use scope_types::GateScopeSelection;
pub use scope_types::GraphIntegrityScopeContract;
pub use scope_types::ManagedGateCache;
pub use scope_types::SemanticGateScopeContract;
use scope_types::is_false;
pub use selection::Selection;
use selection::gate_definition_hash;
pub use selection::select_gates;
use selection::validate_managed_cache;
#[cfg(test)]
use signal_target::SignalRefusal;
pub(crate) use signal_target::process_started_at_ms;
use signal_target::signal_target;
pub(crate) use slot_handoff::MAX_SLOT_WAIT_REQUEUES;
pub(crate) use slot_handoff::SLOT_WAIT_WHILE_HOLDING_ADMISSION;
pub(crate) use slot_handoff::VerificationSlotHandoff;
use storage_probes::GateStorageProbe;
use storage_probes::gate_storage_probes;
use storage_probes::gate_storage_refusal;
use storage_refusals::broker_database_storage_refusal;
use storage_refusals::gate_storage_admission_refusal;
use storage_refusals::gate_storage_refusal_with;
#[cfg(test)]
use timeout_text::ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON;
#[cfg(test)]
use timeout_text::TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON;
#[cfg(test)]
use timeout_text::should_bypass_timeout_text_test_failure_cache;
use timeout_text::test_failure_cache_bypass_reason;
use verdict::begin_gate_artifact_use;
use verdict::claim_gate_verdict;
use verdict::gate_verdict_shard;
use wait::wait_gate_child;
#[cfg(test)]
use wait::wait_gate_child_with_signaler;
#[cfg(test)]
use witnesses::gate_pidfile_session;
pub(crate) use witnesses::running_gate_witnesses_until;

pub const GATES_CONFIG_RELPATH: &str = ".aethyme/gates.toml";

pub const GATE_SCOPE_MANIFEST_SCHEMA_VERSION: u32 = 3;

/// Whether a gate run may reuse a conclusive result for the same tree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CachePolicy {
    #[default]
    Use,
    Bypass,
}

#[cfg(test)]
mod process_group_absence_tests {
    use super::process_group_absent_by;
    use std::time::{Duration, Instant};

    /// `EPERM` from the probe (a group whose last member is exiting) is not
    /// proof of absence and not a reason to give up: polling goes on until
    /// `ESRCH` or the deadline.
    #[test]
    fn eperm_keeps_polling_and_never_proves_absence() {
        let mut answers = vec![
            Some(libc::ESRCH),
            Some(libc::EPERM),
            Some(libc::EPERM),
            None,
        ];
        assert!(process_group_absent_by(
            Instant::now() + Duration::from_secs(5),
            || answers.pop().unwrap()
        ));
        assert!(!process_group_absent_by(
            Instant::now() + Duration::from_millis(50),
            || Some(libc::EPERM)
        ));
        assert!(!process_group_absent_by(
            Instant::now() + Duration::from_secs(5),
            || Some(libc::EINVAL)
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    mod run_refusals;

    #[test]
    fn content_gate_kind_disables_tree_cache_and_rejects_unsafe_configuration() {
        let base = "[[gate]]\nname='editorial'\nkind='content-gate-v1'\nmanifest='gate.json'\ntimeout_seconds=30\n";
        let gates = parse_gates(base).unwrap();
        assert!(gates[0].content_gate_v1);
        assert!(!gates[0].cache);
        assert_eq!(gates[0].command, "aethyme content-gate run 'gate.json'");
        for suffix in [
            "cache=true\n",
            "command='true'\n",
            "triggers=['docs/**']\n",
            "[gate.managed_cache]\nkey='x'\nmax_bytes=1\n",
        ] {
            assert!(parse_gates(&format!("{base}{suffix}")).is_err(), "{suffix}");
        }
        assert!(
            parse_gates("[[gate]]\nname='x'\nkind='content-gate-v1'\nmanifest='gate.json'\n")
                .is_err()
        );
    }

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(unix)]
    #[test]
    fn content_gate_executes_again_on_the_same_tree() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let mut store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let mut gate = parse_gates("[[gate]]\nname='editorial'\nkind='content-gate-v1'\nmanifest='x.json'\ntimeout_seconds=30\n").unwrap().remove(0);
        // The launcher is substituted here solely to test broker cache routing.
        gate.command = "true".into();
        for _ in 0..2 {
            let outcomes = run_all_in(
                &mut store,
                &checkout_root,
                &checkout,
                std::slice::from_ref(&gate),
                None,
                CachePolicy::Use,
                GateStorageLocations::default(),
            )
            .unwrap();
            assert_eq!(outcomes.len(), 1);
            assert_eq!(outcomes[0].status, GateStatus::Pass);
            assert!(!outcomes[0].cached);
        }
    }

    #[cfg(unix)]
    #[test]
    fn content_gate_with_surviving_child_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let mut store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let mut gate = parse_gates("[[gate]]\nname='editorial'\nkind='content-gate-v1'\nmanifest='x.json'\ntimeout_seconds=30\n").unwrap().remove(0);
        // Substitute only the launcher: reproduce a validator descendant that
        // closes its pipes but remains in the broker-supervised process group.
        gate.command = "(/bin/sleep 2) </dev/null >/dev/null 2>&1 & exit 0".into();
        let outcomes = run_all_in(
            &mut store,
            &checkout_root,
            &checkout,
            std::slice::from_ref(&gate),
            None,
            CachePolicy::Bypass,
            GateStorageLocations::default(),
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Error);
        let log = std::fs::read_to_string(outcomes[0].log_path.as_ref().unwrap()).unwrap();
        assert!(
            log.contains("gate writer cleanup could not be confirmed"),
            "{log}"
        );
    }

    #[test]
    fn incomplete_checkout_refuses_gate_before_execution_or_cache_lookup() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        git_in(
            &checkout_root,
            &["update-index", "--skip-worktree", "file.txt"],
        );
        std::fs::remove_file(checkout_root.join("file.txt")).unwrap();
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let mut store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let gate = synthetic_gate("sentinel", true, "touch should-not-run");
        for policy in [CachePolicy::Use, CachePolicy::Bypass] {
            let error = run_all_in(
                &mut store,
                &checkout_root,
                &checkout,
                std::slice::from_ref(&gate),
                None,
                policy,
                GateStorageLocations::default(),
            )
            .unwrap_err();
            assert!(error.to_string().contains("file.txt"), "{error}");
            assert!(!checkout_root.join("should-not-run").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn gate_artifact_admission_waits_for_a_transient_lifecycle_claim() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let claim = crate::file_lock::acquire_repository_lifecycle_lock(&checkout_root).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                drop(claim);
            });
            let guard = begin_gate_artifact_use(&store, &checkout_root, &checkout, None, None)
                .expect("gate admission should wait for the short claim");
            drop(guard);
        });
    }

    #[cfg(unix)]
    #[test]
    fn gate_artifact_admission_respects_an_expired_deadline() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let claim = crate::file_lock::acquire_repository_lifecycle_lock(&checkout_root).unwrap();
        let error = match begin_gate_artifact_use(
            &store,
            &checkout_root,
            &checkout,
            None,
            Some(Instant::now()),
        ) {
            Ok(_) => panic!("expired deadline must not admit a gate"),
            Err(error) => error,
        };
        assert!(
            error
                .to_string()
                .contains("gate admission deadline exhausted"),
            "{error}"
        );
        drop(claim);
    }

    #[cfg(unix)]
    #[test]
    fn gate_artifact_admission_does_not_wait_past_a_live_deadline() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let claim = crate::file_lock::acquire_repository_lifecycle_lock(&checkout_root).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(500));
                drop(claim);
            });
            let deadline = Instant::now() + Duration::from_millis(100);
            assert!(
                begin_gate_artifact_use(&store, &checkout_root, &checkout, None, Some(deadline))
                    .is_err(),
                "a later lock release must not turn an expired admission into success"
            );
        });
    }

    #[test]
    fn managed_cache_shortfall_refuses_admission_on_its_own_volume() {
        let probes = vec![
            GateStorageProbe {
                label: "repository state and gate output",
                path: PathBuf::from("/repo/.aethyme"),
            },
            GateStorageProbe {
                label: "gate checkout",
                path: PathBuf::from("/t7/checkout"),
            },
            GateStorageProbe {
                label: "managed gate cache",
                path: PathBuf::from("/cache/gates/key"),
            },
        ];
        let mut read = Vec::new();
        let refusal = gate_storage_refusal_with(
            &probes,
            |_| None,
            |path| {
                if path.starts_with("/repo") {
                    Some(1)
                } else if path.starts_with("/t7") {
                    Some(2)
                } else {
                    Some(3)
                }
            },
            |path| {
                read.push(path.to_path_buf());
                Some(crate::disk_headroom::DiskHeadroom {
                    bytes: if path.starts_with("/cache") {
                        1024 * 1024 * 1024
                    } else {
                        10 * 1024 * 1024 * 1024
                    },
                    inodes: Some(200_000),
                })
            },
        );

        let refusal = refusal.expect("the managed cache is below the gate floor");
        assert!(refusal.contains("managed gate cache storage at /cache/gates/key"));
        assert_eq!(
            read,
            probes
                .iter()
                .map(|probe| probe.path.clone())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn storage_refusal_records_a_nonverdict_without_creating_gate_output() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = Gate {
            name: "cargo".into(),
            command: "cargo test".into(),
            content_gate_v1: false,
            explicit_only: false,
            cost: 1,
            triggers: Vec::new(),
            cache: false,
            timeout_seconds: None,
            resources: Vec::new(),
            resource_ttl_seconds: 60,
            resource_wait_seconds: 0,
            max_load_per_cpu: None,
            managed_cache: None,
            definition_hash: "definition".into(),
            matcher: None,
        };
        let progress = Lines::default();

        let outcome = gate_storage_resource_failure(
            &mut store,
            &gate,
            "tree",
            None,
            "managed cache is below the gate reserve",
            None,
            &progress,
        )
        .unwrap();

        assert_eq!(outcome.status, GateStatus::Error);
        assert_eq!(
            outcome.failure_class,
            Some(GateFailureClass::ResourceContention)
        );
        assert!(outcome.is_host_fault());
        assert_eq!(outcome.output_bytes, None);
        assert_eq!(outcome.log_path, None);
        assert!(!root.path().join(".aethyme/logs/gates").exists());
        assert!(progress.0.lock().unwrap()[0].contains("managed cache"));
    }

    #[test]
    fn storage_refusal_is_not_persisted_when_broker_database_admission_fails() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("cargo", false, "touch should-not-run");
        let before_events = store.events_after(0, 100).unwrap();
        let before_rows: i64 = rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM gate_results WHERE gate_name = 'cargo'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let artifact_marker_seen = std::cell::Cell::new(false);

        let outcomes = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| Some("broker database is below the gate reserve".to_string()),
            |_, _, _, _| {
                artifact_marker_seen.set(matches!(
                    crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                        &checkout_root,
                        &checkout_root,
                    ),
                    Ok(
                        crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended
                        )
                    )
                ));
                Some("gate checkout is below the gate reserve".to_string())
            },
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Error);
        assert!(
            artifact_marker_seen.get(),
            "marker must precede storage admission"
        );
        assert_eq!(
            outcomes[0].failure_class,
            Some(GateFailureClass::ResourceContention)
        );
        let after_rows: i64 = rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM gate_results WHERE gate_name = 'cargo'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(after_rows, before_rows);
        assert_eq!(
            store.events_after(0, 100).unwrap().len(),
            before_events.len()
        );
        assert!(progress.0.lock().unwrap().iter().any(|line| {
            line.contains("storage refusal is unrecorded")
                && line.contains("broker database is below the gate reserve")
        }));
        assert!(!checkout_root.join(".aethyme/logs/gates").exists());
        assert!(!checkout_root.join("should-not-run").exists());
    }

    #[test]
    fn overlapping_gate_request_reuses_the_durable_producer_verdict() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("shared", true, "false");
        let tree = checkout.working_tree_hash().unwrap();
        let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        let shard = gate_verdict_shard(&gate, &tree, profile.digest().unwrap());
        let producer_claim = crate::file_lock::ExclusiveFileLock::try_acquire(
            crate::file_lock::open_gate_verdict_lock(&checkout_root, shard).unwrap(),
        )
        .unwrap()
        .unwrap();

        struct EarlyWorker;
        impl GateProgressSink for EarlyWorker {
            fn report(&self, line: &str) {
                panic!("early verification must not wait: {line}");
            }

            fn early_verification_cancelled(&self) -> Option<bool> {
                Some(false)
            }
        }
        let (early_claim, early_waited) =
            claim_gate_verdict(&checkout_root, shard, None, &EarlyWorker).unwrap();
        assert!(early_claim.is_none());
        assert!(!early_waited);

        struct OnWait<F>(std::sync::Mutex<Option<F>>);
        impl<F: FnOnce() + Send> GateProgressSink for OnWait<F> {
            fn report(&self, line: &str) {
                if line == "Waiting for an in-flight gate verdict" {
                    self.0.lock().unwrap().take().unwrap()();
                }
            }
        }
        let producer_run = std::sync::atomic::AtomicI64::new(0);
        let run = &producer_run;
        let provenance = profile.provenance();
        let result = NewGateResult {
            gate_name: gate.name.clone(),
            tree_hash: tree,
            definition_hash: gate.definition_hash.clone(),
            status: GateStatus::Pass,
            failure_class: None,
            exit_code: Some(0),
            duration_ms: Some(10),
            wait_duration_ms: Some(0),
            first_output_ms: None,
            output_bytes: Some(0),
            log_path: None,
            session_id: None,
        };
        let progress = OnWait(std::sync::Mutex::new(Some(move || {
            let mut writer = BrokerStore::open(&database).unwrap();
            let id = writer
                .record_gate_result_with_execution_profile(
                    &result,
                    &crate::GateEnvironment::default(),
                    Some(&provenance),
                )
                .unwrap();
            run.store(id, std::sync::atomic::Ordering::Relaxed);
            drop(producer_claim);
        })));
        let outcomes = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &SequencedAdmissionHost::new(vec![None]),
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
            |_, _| profile.clone(),
        )
        .unwrap();

        let producer_run = producer_run.load(std::sync::atomic::Ordering::Relaxed);
        assert!(producer_run > 0);
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].cached);
        assert_eq!(outcomes[0].run_id, Some(producer_run));
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        assert!(outcomes[0].wait_duration_ms.unwrap() > 0);
        assert!(!checkout_root.join(".aethyme/logs/gates").exists());
    }

    #[test]
    fn cached_verdict_survives_a_refused_telemetry_write() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("cached", true, "false");
        let tree = checkout.working_tree_hash().unwrap();
        let execution_profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        let cache_provenance = execution_profile.provenance();
        assert_eq!(
            cache_provenance.execution_profile_digest.as_deref(),
            execution_profile.digest(),
            "the synthetic cached row must use the captured profile"
        );
        assert!(
            execution_profile.digest().is_some(),
            "the telemetry fixture must supply a complete profile"
        );
        store
            .record_gate_result_with_execution_profile(
                &NewGateResult {
                    gate_name: gate.name.clone(),
                    tree_hash: tree,
                    definition_hash: gate.definition_hash.clone(),
                    status: GateStatus::Pass,
                    failure_class: None,
                    exit_code: Some(0),
                    duration_ms: Some(1),
                    wait_duration_ms: Some(0),
                    first_output_ms: None,
                    output_bytes: Some(0),
                    log_path: None,
                    session_id: None,
                },
                &crate::GateEnvironment::default(),
                Some(&cache_provenance),
            )
            .unwrap();
        let before = store.events_after(0, 100).unwrap();
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);

        let profile_captures = std::cell::Cell::new(0);
        let profile_marker_seen = std::cell::Cell::new(false);
        let outcomes = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| Some("broker database is below the gate reserve".to_string()),
            |_, _, _, _| panic!("a cache hit cannot dispatch a gate"),
            |_, _| {
                profile_captures.set(profile_captures.get() + 1);
                profile_marker_seen.set(matches!(
                    crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                        &checkout_root,
                        &checkout_root,
                    ),
                    Ok(
                        crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended
                        )
                    )
                ));
                execution_profile.clone()
            },
        )
        .unwrap();

        assert_eq!(profile_captures.get(), 1);
        assert!(
            profile_marker_seen.get(),
            "profile probes need a visible marker"
        );
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].cached);
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        assert_eq!(store.events_after(0, 100).unwrap().len(), before.len());
        assert!(progress.0.lock().unwrap().iter().any(|line| {
            line.contains("cache hit event unrecorded") && line.contains("below the gate reserve")
        }));
        assert!(!checkout_root.join(".aethyme/logs/gates").exists());
    }

    #[cfg(unix)]
    #[test]
    fn uncertain_profile_probe_retains_marker_and_refuses_gate_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("uncertain-profile", true, "touch profile-child-started");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);

        let result = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| panic!("uncertain profile must not reach gate admission"),
            |_, _| crate::gate_profile::ExecutionProfile::fixture_uncertain(),
        );

        assert!(result.is_err());
        assert!(!checkout_root.join("profile-child-started").exists());
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root,
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer { .. }
            )
        ));
    }

    #[cfg(unix)]
    #[test]
    fn quiescent_incomplete_profile_runs_uncached_and_settles_marker() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("quiescent-profile", true, "touch profile-child-started");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);

        let outcomes = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
            |_, _| crate::gate_profile::ExecutionProfile::fixture_incomplete_quiescent(),
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        assert!(!outcomes[0].cached);
        assert!(checkout_root.join("profile-child-started").exists());
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root,
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn unwinding_after_dispatch_attempt_retains_predispatch_marker() {
        let root = tempfile::tempdir().unwrap();
        init_repo(root.path());
        let producer = match crate::file_lock::artifact_use::begin_artifact_use(
            root.path(),
            root.path(),
            0,
            "gate-test:0:dispatch-unwind",
        )
        .unwrap()
        {
            crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => *producer,
            crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => {
                panic!("Unix test filesystem should support directory sync")
            }
        };
        let guard = GateArtifactUseGuard::with_producer(producer);
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut guard = guard;
            guard.dispatch_attempted();
            panic!("simulated interruption after the dispatch boundary");
        }));

        assert!(unwind.is_err());
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(root.path(), root.path())
                .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer { .. }
            )
        ));
    }

    #[test]
    fn low_storage_admission_still_cancels_an_obsolete_gate_run() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let session = store
            .register_session(&crate::types::NewSession {
                worktree_path: checkout_root.display().to_string(),
                branch: "agent/test-low-storage-cancellation".to_string(),
                origin: crate::types::SessionOrigin::Adopted,
                task: None,
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        let session_id = session.id;
        let gate = synthetic_gate("slow", false, "touch should-not-run");
        let pidfile = running_dir(&checkout_root).join(format!("{session_id}-slow.pid"));
        std::fs::create_dir_all(pidfile.parent().unwrap()).unwrap();
        std::fs::write(
            &pidfile,
            GatePidRecord {
                pgid: 1,
                tree: "obsolete-tree".to_string(),
                pid: Some(1),
                start: None,
                run: None,
                checkout: None,
            }
            .render(),
        )
        .unwrap();
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let pidfile_at_admission = pidfile.clone();

        let outcomes = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            Some(session_id),
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            move |_, _, _, _| {
                assert!(
                    !pidfile_at_admission.exists(),
                    "obsolete gate cancellation must precede dispatch admission"
                );
                Some("checkout is below the gate reserve".to_string())
            },
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Error);
        assert_eq!(
            outcomes[0].failure_class,
            Some(GateFailureClass::ResourceContention)
        );
        assert!(!pidfile.exists());
        assert!(!checkout_root.join(".aethyme/logs/gates").exists());
        assert!(!checkout_root.join("should-not-run").exists());
        let cancelled: i64 = rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM gate_results
                 WHERE gate_name = 'slow' AND tree_hash = 'obsolete-tree'
                   AND session_id = ?1
                   AND status = 'cancelled'",
                [session_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cancelled, 1);
    }

    fn synthetic_gate(name: &str, cache: bool, command: &str) -> Gate {
        Gate {
            name: name.to_string(),
            command: command.to_string(),
            content_gate_v1: false,
            explicit_only: false,
            cost: 1,
            triggers: Vec::new(),
            cache,
            timeout_seconds: None,
            resources: Vec::new(),
            resource_ttl_seconds: 60,
            resource_wait_seconds: 0,
            max_load_per_cpu: None,
            managed_cache: None,
            definition_hash: format!("{name}-definition"),
            matcher: None,
        }
    }

    #[cfg(unix)]
    fn run_test_gate_entrypoint(
        checkout_root: PathBuf,
        database: PathBuf,
        command: String,
    ) -> std::thread::JoinHandle<Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError>> {
        std::thread::spawn(move || {
            let mut store = BrokerStore::open(&database).unwrap();
            let checkout = GitRepo::discover(&checkout_root).unwrap();
            let mut gate = synthetic_gate("artifact-admission", false, &command);
            gate.timeout_seconds = Some(10);
            let progress = Lines::default();
            let admission_host = SequencedAdmissionHost::new(vec![None]);
            run_selections_with_admission(
                &mut store,
                &checkout_root,
                &checkout,
                vec![Selection {
                    gate: &gate,
                    triggered_by: None,
                    owner_paths: Vec::new(),
                }],
                None,
                CachePolicy::Bypass,
                GateRuntimeContext {
                    fresh_checkout: false,
                    slot_handoff: None,
                    progress: &progress,
                    admission_host: &admission_host,
                    deadline: None,
                    comparison_base: None,
                    storage: GateStorageLocations::default(),
                },
                |_, _| None,
                |_, _, _, _| None,
            )
        })
    }

    #[cfg(unix)]
    #[test]
    fn real_gate_selection_refuses_busy_admission_and_holds_it_until_settlement() {
        use std::time::{Duration, Instant};

        let owner = tempfile::tempdir().unwrap();
        let checkout_root = owner.path().join("checkout");
        init_repo(&checkout_root);
        let database = owner.path().join("broker.db");
        let reservation = match crate::file_lock::artifact_use::try_artifact_use_reclaimer(
            &checkout_root,
            &checkout_root,
        )
        .unwrap()
        {
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(reservation) => {
                reservation
            }
            blocked => panic!("fresh checkout should admit the test reclaimer: {blocked:?}"),
        };

        let conflict_sentinel = checkout_root.join(".artifact-conflict-started");
        let refused = run_test_gate_entrypoint(
            checkout_root.clone(),
            database.clone(),
            "touch .artifact-conflict-started".into(),
        )
        .join()
        .unwrap();
        assert!(
            refused.is_err(),
            "busy artifact admission must abort before dispatch"
        );
        assert!(
            !conflict_sentinel.exists(),
            "the real gate entrypoint must not dispatch after artifact admission refusal"
        );
        drop(reservation);

        let ready = checkout_root.join(".artifact-ready");
        let release = checkout_root.join(".artifact-release");
        let running = run_test_gate_entrypoint(
            checkout_root.clone(),
            database,
            "touch .artifact-ready; while [ ! -e .artifact-release ]; do /bin/sleep 0.01; done"
                .into(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let ready_seen = ready.exists();
        let producer_is_busy = matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root
            ),
            Ok(
                crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                    crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended
                )
            )
        );
        let release_result = std::fs::write(&release, b"continue");
        let completed = running.join().unwrap().unwrap();

        assert!(release_result.is_ok(), "could not release controlled gate");
        assert!(
            ready_seen,
            "controlled gate did not reach its running sentinel"
        );
        assert!(
            producer_is_busy,
            "the actual gate entrypoint was not admitted"
        );
        assert_eq!(completed.len(), 1);
        assert_eq!(completed[0].status, GateStatus::Pass);
        let _ = std::fs::remove_file(ready);
        let _ = std::fs::remove_file(release);
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn working_tree_clean_filter_runs_under_artifact_use_marker() {
        let owner = tempfile::tempdir().unwrap();
        let checkout_root = owner.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        std::fs::write(
            checkout_root.join(".gitattributes"),
            "filter-input.txt filter=observe-marker\n",
        )
        .unwrap();
        std::fs::write(checkout_root.join("filter-input.txt"), b"initial\n").unwrap();
        let commit = std::process::Command::new("git")
            .args(["add", "--", ".gitattributes", "filter-input.txt"])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(commit.success());
        let commit = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Gate test",
                "-c",
                "user.email=gate@example.invalid",
                "commit",
                "-m",
                "add filter fixture",
            ])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(commit.success());

        let filter_script = owner.path().join("observe-filter.sh");
        let filter_observed = owner.path().join("filter-observed");
        std::fs::write(
            &filter_script,
            "#!/bin/sh\nfor marker in .aethyme/run/artifact-use/*.markers/*.json; do\n  if [ -f \"$marker\" ]; then : > \"$1\"; break; fi\ndone\ncat\n",
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&filter_script).unwrap().permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&filter_script, permissions).unwrap();
        let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
        let clean_command = format!("sh {} {}", quote(&filter_script), quote(&filter_observed));
        let config = std::process::Command::new("git")
            .args(["config", "filter.observe-marker.clean", &clean_command])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(config.success());
        let config = std::process::Command::new("git")
            .args(["config", "filter.observe-marker.required", "true"])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(config.success());
        std::fs::write(checkout_root.join("filter-input.txt"), b"changed\n").unwrap();

        let database = owner.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("filter-marker", false, "true");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let outcomes = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        assert!(
            filter_observed.exists(),
            "the working-tree clean filter must observe the marker before it can write"
        );
    }

    /// A gate whose child ran but whose process identity could not be
    /// captured: the gate kills and reaps it and clears the marker instead of
    /// leaving a `pre_dispatch` file no reconciler may remove.
    #[cfg(unix)]
    #[test]
    fn a_failed_identity_capture_clears_the_marker_after_the_child_is_reaped() {
        let owner = tempfile::tempdir().unwrap();
        let checkout_root = owner.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = owner.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("capture-failure", false, "true");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let recorder = crate::phase_telemetry::Recorder::default();
        crate::file_lock::artifact_use::FAIL_IDENTITY_CAPTURE.with(|flag| flag.set(true));
        let outcomes = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            run_selections_with_admission(
                &mut store,
                &checkout_root,
                &checkout,
                vec![Selection {
                    gate: &gate,
                    triggered_by: None,
                    owner_paths: Vec::new(),
                }],
                None,
                CachePolicy::Use,
                GateRuntimeContext {
                    fresh_checkout: false,
                    slot_handoff: None,
                    progress: &progress,
                    admission_host: &admission_host,
                    deadline: None,
                    comparison_base: None,
                    storage: GateStorageLocations::default(),
                },
                |_, _| None,
                |_, _, _, _| None,
            )
        };
        crate::file_lock::artifact_use::FAIL_IDENTITY_CAPTURE.with(|flag| flag.set(false));
        let outcomes = outcomes.unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_ne!(
            outcomes[0].status,
            GateStatus::Pass,
            "a gate that could not be tracked does not pass"
        );
        let runtime = checkout_root.join(".aethyme/run/artifact-use");
        let markers = std::fs::read_dir(&runtime)
            .unwrap()
            .filter_map(|entry| {
                let path = entry.unwrap().path();
                path.to_string_lossy().ends_with(".markers").then_some(path)
            })
            .flat_map(|dir| std::fs::read_dir(dir).unwrap())
            .count();
        assert_eq!(markers, 0, "the marker was cleared");
        assert_eq!(
            recorder
                .totals()
                .1
                .get("artifact_use_marker_cleared_after_capture_failure")
                .copied(),
            Some(1)
        );
    }

    #[cfg(unix)]
    #[test]
    fn completed_nonzero_clean_filter_settles_marker_without_dispatch() {
        assert_clean_filter_failure_settles_marker(false);
    }

    #[cfg(unix)]
    #[test]
    fn stopped_timed_out_clean_filter_settles_marker_without_dispatch() {
        assert_clean_filter_failure_settles_marker(true);
    }

    #[cfg(unix)]
    fn assert_clean_filter_failure_settles_marker(timeout: bool) {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        std::fs::write(
            checkout_root.join(".gitattributes"),
            "filter-input.txt filter=fail-clean\n",
        )
        .unwrap();
        std::fs::write(checkout_root.join("filter-input.txt"), b"initial\n").unwrap();
        let add = std::process::Command::new("git")
            .args(["add", "--", ".gitattributes", "filter-input.txt"])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(add.success());
        let commit = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Gate test",
                "-c",
                "user.email=gate@example.invalid",
                "commit",
                "-m",
                "add failing filter fixture",
            ])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(commit.success());
        let filter_command = if timeout {
            "printf started > .git/timeout-filter-started; sleep 30; cat"
        } else {
            "exit 1"
        };
        let config = std::process::Command::new("git")
            .args(["config", "filter.fail-clean.clean", filter_command])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(config.success());
        let config = std::process::Command::new("git")
            .args(["config", "filter.fail-clean.required", "true"])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(config.success());
        std::fs::write(checkout_root.join("filter-input.txt"), b"changed\n").unwrap();

        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("failing-clean-filter", false, "touch should-not-run");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let _git_deadline =
            timeout.then(|| crate::git::limit_git_until(Instant::now() + Duration::from_secs(3)));
        let result = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
        );

        assert!(result.is_err());
        if timeout {
            assert!(checkout_root.join(".git/timeout-filter-started").exists());
        }
        assert!(!checkout_root.join("should-not-run").exists());
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root,
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn closed_session_gate_refuses_before_dispatching_child() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let session = store
            .register_session(&crate::types::NewSession {
                worktree_path: checkout_root.display().to_string(),
                branch: "agent/test-closed-gate-marker".to_string(),
                origin: crate::types::SessionOrigin::Spawned,
                task: None,
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        store
            .set_session_status(session.id, crate::SessionStatus::Closed, None)
            .unwrap();
        let gate = synthetic_gate("closed-session", false, "touch closed-child-started");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);

        let result = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            Some(session.id),
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
        );

        assert!(result.is_err());
        assert!(!checkout_root.join("closed-child-started").exists());
    }

    /// The command sees the idle capacity derived from the reading its log
    /// header records, and no value at all when the load was not measured --
    /// not one inherited from whatever started the broker.
    #[test]
    fn gate_command_receives_the_measured_idle_cpus_or_none() {
        let seen_by = |environment: &GateEnvironment| {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap().join("repo");
            init_repo(&root);
            let run_dir = temp.path().join("run");
            std::fs::create_dir(&run_dir).unwrap();
            let log = temp.path().join("log");
            let database = std::cell::OnceCell::new();
            let labels = crate::gate_debris::GateRunLabels::new("idle", None, "synthetic");
            let lines = Lines::default();
            let outcome = run_gate_command(
                "printf %s \"${AETHYME_GATE_IDLE_CPUS-unset}\" > seen",
                command_context(
                    &root,
                    &run_dir,
                    &log,
                    environment,
                    &lines,
                    &database,
                    &labels,
                ),
                &mut GateArtifactUseGuard::without_marker(),
            )
            .unwrap();
            assert_eq!(outcome.exit_code, Some(0));
            std::fs::read_to_string(root.join("seen")).unwrap()
        };
        let measured = GateEnvironment {
            load_avg_1m_start: Some(3.4),
            cpu_count: Some(10),
            ..GateEnvironment::default()
        };
        assert_eq!(seen_by(&measured), "6");
        assert_eq!(seen_by(&GateEnvironment::default()), "unset");
    }

    #[test]
    fn bounded_command_refuses_expired_dispatch_and_late_success() {
        let root = tempfile::tempdir().unwrap();
        let deadline = Some(Instant::now() - Duration::from_secs(1));
        let environment = GateEnvironment::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("deadline", None, "synthetic");
        let lines = Lines::default();
        let log = root.path().join("log");
        let context = || GateCommandContext {
            cwd: root.path(),
            comparison_base: None,
            available_bytes: None,
            available_inodes: None,
            environment: &environment,
            log_path: &log,
            run_dir: root.path(),
            session_id: None,
            gate_name: "deadline",
            content_gate_v1: false,
            tree: "synthetic",
            worker_id: "deadline",
            owner_paths: &[],
            subprocess_path: None,
            configured_timeout_seconds: Some(1),
            timeout_seconds: Some(1),
            absolute_deadline: deadline,
            started: Instant::now(),
            progress: &lines,
            resources: None,
            managed_cache: None,
            broker_database: &database,
            command_process_group: None,
            run_labels: &labels,
        };
        let result = run_gate_command(
            "touch dispatched",
            context(),
            &mut GateArtifactUseGuard::without_marker(),
        );
        assert_eq!(result.err().unwrap().kind(), std::io::ErrorKind::TimedOut);
        assert!(!root.path().join("dispatched").exists());
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        assert!(child.wait().unwrap().success());
        let group = i32::try_from(child.id()).unwrap();
        let collector = std::sync::Arc::new(std::sync::Mutex::new(
            bounded_log::BoundedGateLog::create(&log).unwrap(),
        ));
        let drain_failed = std::sync::atomic::AtomicBool::new(false);
        let resource_stop_requested = std::sync::atomic::AtomicBool::new(false);
        let renewal_error = std::sync::Mutex::new(None);
        request_resource_stop(
            &resource_stop_requested,
            &renewal_error,
            "injected late renewal failure".to_string(),
        );
        let mut signals = Vec::new();
        let (result, late) = wait_gate_child_with_signaler(
            &mut child,
            &context(),
            group,
            &collector,
            &drain_failed,
            &resource_stop_requested,
            |process_group, signal| {
                signals.push((process_group, signal));
                Ok(())
            },
        );
        assert!(result.unwrap().success());
        assert!(
            signals.is_empty(),
            "a reaped child group must never be signalled"
        );
        assert!(
            late,
            "production completion observer must reject late success"
        );
        assert!(
            !command_completion_is_late(None),
            "ordinary legacy completion keeps its existing semantics"
        );
    }

    #[cfg(unix)]
    #[test]
    fn renewal_failure_is_signalled_by_the_waiter_while_child_is_unreaped() {
        use std::os::unix::process::CommandExt;

        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("log");
        let environment = GateEnvironment::default();
        let progress = Lines::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("renewal-stop", None, "synthetic");
        let context = GateCommandContext {
            cwd: root.path(),
            comparison_base: None,
            available_bytes: None,
            available_inodes: None,
            environment: &environment,
            log_path: &log,
            run_dir: root.path(),
            session_id: None,
            gate_name: "renewal-stop",
            content_gate_v1: false,
            tree: "synthetic",
            worker_id: "renewal-stop",
            owner_paths: &[],
            subprocess_path: None,
            configured_timeout_seconds: Some(2),
            timeout_seconds: Some(2),
            absolute_deadline: None,
            started: Instant::now(),
            progress: &progress,
            resources: None,
            managed_cache: None,
            broker_database: &database,
            command_process_group: None,
            run_labels: &labels,
        };
        let collector = std::sync::Arc::new(std::sync::Mutex::new(
            bounded_log::BoundedGateLog::create(&log).unwrap(),
        ));
        let drain_failed = std::sync::atomic::AtomicBool::new(false);
        let resource_stop_requested =
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let renewal_error = std::sync::Arc::new(std::sync::Mutex::new(None));
        let mut command = std::process::Command::new("/bin/sleep");
        command.arg("30").process_group(0);
        let mut child = command.spawn().unwrap();
        let process_group = i32::try_from(child.id()).unwrap();

        let renewer_stop = resource_stop_requested.clone();
        let renewer_error = renewal_error.clone();
        let renewer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            request_resource_stop(
                &renewer_stop,
                &renewer_error,
                "injected resource renewal failure".to_string(),
            );
        });
        let mut signals = Vec::new();
        let (result, timed_out) = wait_gate_child_with_signaler(
            &mut child,
            &context,
            process_group,
            &collector,
            &drain_failed,
            &resource_stop_requested,
            |owned_group, signal| {
                assert_eq!(owned_group, process_group);
                signals.push(signal);
                signal_owned_process_group(owned_group, signal)
            },
        );
        renewer.join().unwrap();

        let status = result.unwrap();
        assert!(!status.success(), "renewal failure must stop the live gate");
        assert!(!timed_out);
        assert_eq!(signals, [libc::SIGTERM]);
        assert_eq!(
            renewal_error.lock().unwrap().as_deref(),
            Some("injected resource renewal failure")
        );
    }

    fn managed_gate_writer_lifecycle(command: &str, expected_quarantine: bool) {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let checkout = GitRepo::discover(&root).unwrap();
        let mut store = BrokerStore::open(&owner.path().join("broker.db")).unwrap();
        let resource_db = owner.path().join("host-state/resources.db");
        let mut gate = synthetic_gate("writer-lifecycle", false, command);
        gate.managed_cache = Some(ManagedGateCache {
            key: "writer-cache".into(),
            max_bytes: 1024 * 1024,
        });
        let progress = Lines::default();
        let host = SequencedAdmissionHost::new(vec![None]);
        let outcomes = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::Captured {
                    host_resource_db_path: Some(resource_db.clone()),
                    host_cache_dir: Some(owner.path().join("cache")),
                },
            },
            |_, _| None,
            |_, _, _, _| None,
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        let outcome = &outcomes[0];
        let mut coordinator = crate::HostResourceCoordinator::open(&resource_db).unwrap();
        let request = crate::HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: "independent-cache-writer".into(),
            repository: git_origin_fingerprint(&checkout),
            worktree_fingerprint: "independent".into(),
            run_id: "independent".into(),
            ttl_seconds: 60,
            holder_pid: Some(std::process::id()),
            resources: vec![crate::HostResourceRequirement {
                key: "managed_cache".into(),
                resource: crate::HostResourceKind::ExclusiveKey {
                    name: managed_cache_lease_name(
                        &git_origin_fingerprint(&checkout),
                        "writer-cache",
                    ),
                },
            }],
        };
        if expected_quarantine {
            assert_eq!(outcome.status, GateStatus::Error);
            assert!(
                coordinator.acquire(&request).is_err(),
                "a second writer acquired a possibly live cache"
            );
            let cache = outcome.managed_cache.as_ref().unwrap();
            assert_eq!(
                cache.bytes_after, None,
                "live-writer bytes cannot be a settled measurement"
            );
            let log = std::fs::read_to_string(outcome.log_path.as_ref().unwrap()).unwrap();
            assert!(
                log.contains("gate writer cleanup could not be confirmed"),
                "quarantine reason was omitted from the gate log:\n{log}"
            );
            assert!(
                log.contains("gate artifact-use settlement could not be confirmed"),
                "artifact settlement reason was omitted from the gate log:\n{log}"
            );
            let states: Vec<String> = rusqlite::Connection::open(&resource_db)
                .unwrap()
                .prepare("SELECT state FROM resource_leases ORDER BY generation")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(states, ["quarantined"]);
        } else {
            assert_eq!(outcome.status, GateStatus::Pass);
            let next = coordinator.acquire(&request).unwrap();
            coordinator
                .release(
                    &next.lease.lease_id,
                    next.lease.generation,
                    &next.ownership_token,
                )
                .unwrap();
        }
    }

    #[test]
    fn closed_pipe_descendant_quarantines_cache_before_another_writer_can_acquire() {
        // Finite even if the production guard is deliberately removed. Closing
        // both streams makes output EOF insufficient as a liveness proof.
        managed_gate_writer_lifecycle(
            "(/bin/sleep 5; printf late >> \"$AETHYME_GATE_CACHE_DIR/late\") </dev/null >/dev/null 2>&1 & exit 0",
            true,
        );
    }

    #[test]
    fn quiescent_gate_releases_cache_for_another_writer() {
        managed_gate_writer_lifecycle("printf completed", false);
    }

    #[test]
    fn gate_group_probe_preserves_live_owned_children_and_rejects_invalid_ids() {
        use std::os::unix::process::CommandExt;
        assert!(gate_process_group_absent(0));
        assert!(!gate_process_group_absent(-1));
        let mut child = std::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let process_group = i32::try_from(child.id()).unwrap();
        let absent = gate_process_group_absent(process_group);
        let record = GatePidRecord {
            pgid: process_group,
            tree: "synthetic".into(),
            pid: Some(i32::MAX),
            start: Some(1),
            run: None,
            checkout: None,
        };
        let checked_active = checked_gate_record_active(&record);
        // Signal only this still-owned, unreaped child, never a saved group id.
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!absent, "a live group was treated as quiescent");
        assert_eq!(
            checked_active,
            Some(true),
            "a live group protects children even when its recorded leader is absent"
        );
        assert!(gate_process_group_absent(process_group));
        assert_eq!(checked_gate_record_active(&record), Some(false));
    }

    #[test]
    fn gate_command_drains_stdout_and_stderr_into_the_bounded_log() {
        let root = tempfile::tempdir().unwrap();
        init_repo(root.path());
        let log_dir = root.path().join(".aethyme/logs/gates");
        let run_dir = root.path().join(".aethyme/run");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        let log_path = log_dir.join("gate.log");
        let environment = GateEnvironment::default();
        let progress = Lines::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("bounded-output", None, "synthetic");
        let producer = match crate::file_lock::artifact_use::begin_artifact_use(
            root.path(),
            root.path(),
            0,
            "gate-test:0:child-settlement",
        )
        .unwrap()
        {
            crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => *producer,
            crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => {
                panic!("Unix test filesystem should support directory sync")
            }
        };
        let mut artifact_use = GateArtifactUseGuard::with_producer(producer);
        let status = run_gate_command(
            "printf stdout; printf stderr >&2",
            command_context(
                root.path(),
                &run_dir,
                &log_path,
                &environment,
                &progress,
                &database,
                &labels,
            ),
            &mut artifact_use,
        )
        .unwrap();

        assert_eq!(status.exit_code, Some(0));
        assert_eq!(status.output_bytes, 12);
        assert!(status.first_output_ms.is_some());
        assert!(status.capture_error.is_none());
        let log = std::fs::read_to_string(log_path).unwrap();
        assert!(log.contains("stdout"));
        assert!(log.contains("stderr"));
        drop(artifact_use);
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(root.path(), root.path())
                .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
        assert!(
            std::fs::metadata(log_dir.join("gate.log")).unwrap().len()
                <= bounded_log::MAX_LOG_BYTES
        );
    }

    #[test]
    fn gate_command_drains_both_streams_past_the_log_cap() {
        const STREAM_BYTES: u64 = 3_000_000;

        let root = tempfile::tempdir().unwrap();
        init_repo(root.path());
        let log_dir = root.path().join(".aethyme/logs/gates");
        let run_dir = root.path().join(".aethyme/run");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        let log_path = log_dir.join("gate.log");
        let environment = GateEnvironment::default();
        let progress = Lines::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("bounded-output", None, "synthetic");
        let outcome = run_gate_command(
            "head -c 3000000 /dev/zero; head -c 3000000 /dev/zero >&2",
            command_context(
                root.path(),
                &run_dir,
                &log_path,
                &environment,
                &progress,
                &database,
                &labels,
            ),
            &mut GateArtifactUseGuard::without_marker(),
        )
        .unwrap();

        assert_eq!(outcome.exit_code, Some(0));
        assert_eq!(outcome.output_bytes, STREAM_BYTES * 2);
        assert!(outcome.capture_error.is_none());
        assert!(
            std::fs::metadata(&log_path).unwrap().len() <= bounded_log::MAX_LOG_BYTES,
            "the complete output count must not imply an unbounded log"
        );
    }

    #[test]
    fn descendant_held_output_pipe_is_bounded_and_never_a_pass() {
        let root = tempfile::tempdir().unwrap();
        init_repo(root.path());
        let log_dir = root.path().join(".aethyme/logs/gates");
        let run_dir = root.path().join(".aethyme/run");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        let log_path = log_dir.join("gate.log");
        let environment = GateEnvironment::default();
        let progress = Lines::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("bounded-output", None, "synthetic");
        let outcome = run_gate_command(
            "(/bin/sleep 3) & printf finished; exit 0",
            command_context(
                root.path(),
                &run_dir,
                &log_path,
                &environment,
                &progress,
                &database,
                &labels,
            ),
            &mut GateArtifactUseGuard::without_marker(),
        )
        .unwrap();
        let (status, class, exit) = classify_gate_result("sh -c gate", &log_path, Ok(outcome));
        assert_eq!(status, GateStatus::Error);
        assert_eq!(class, Some(GateFailureClass::Environment));
        assert_eq!(exit, Some(0));
        assert_eq!(cached_failure_class(status), None);
        assert!(std::fs::metadata(&log_path).unwrap().len() <= bounded_log::MAX_LOG_BYTES);
        std::thread::sleep(Duration::from_secs(2));
    }

    #[test]
    fn bounded_prepared_command_rechecks_deadline_before_spawn() {
        let root = tempfile::tempdir().unwrap();
        let mut command = std::process::Command::new("/bin/sh");
        command
            .args(["-c", "touch dispatched"])
            .current_dir(root.path());
        let allowance = Some(Instant::now() - Duration::from_secs(1));
        let error = match spawn_gate_command(&mut command, allowance) {
            Err(error) => error,
            Ok(mut child) => {
                let status = child
                    .wait()
                    .expect("reap the test-owned unexpected dispatch");
                panic!("expired allowance dispatched a child: {status}");
            }
        };
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(!root.path().join("dispatched").exists());
    }

    #[derive(Default)]
    struct Lines(std::sync::Mutex<Vec<String>>);

    impl GateProgressSink for Lines {
        fn report(&self, line: &str) {
            self.0.lock().unwrap().push(line.to_string());
        }
    }

    struct SequencedAdmissionHost {
        samples: Vec<Option<crate::gate_admission::LoadSample>>,
        next: std::cell::Cell<usize>,
    }

    impl SequencedAdmissionHost {
        fn new(samples: Vec<Option<crate::gate_admission::LoadSample>>) -> Self {
            Self {
                samples,
                next: std::cell::Cell::new(0),
            }
        }
    }

    impl crate::gate_admission::AdmissionHost for SequencedAdmissionHost {
        fn sample(&self) -> Option<crate::gate_admission::LoadSample> {
            let index = self.next.get().min(self.samples.len().saturating_sub(1));
            self.next.set(self.next.get().saturating_add(1));
            self.samples.get(index).copied().flatten()
        }

        fn sleep(&self, _duration: Duration) {}
    }

    /// A gate queued behind another names the holder and keeps saying so,
    /// instead of one line followed by minutes of silence.
    #[test]
    fn a_gate_waiting_for_an_owner_lock_names_its_holder_and_keeps_reporting() {
        let owners = tempfile::tempdir().unwrap();
        let paths = vec!["src/lib.rs".to_string()];
        let quiet = Lines::default();
        let held = GateOwnerLocks::acquire(
            owners.path(),
            "unit",
            &paths,
            &format!("s812 since={}", crate::clock::epoch_ms() - 190_000),
            Duration::from_millis(100),
            &quiet,
            (owners.path(), Some(812)),
        )
        .unwrap();
        assert!(
            quiet.0.lock().unwrap().is_empty(),
            "a free lock reported a wait"
        );

        let lines = std::sync::Arc::new(Lines::default());
        let waiter_lines = std::sync::Arc::clone(&lines);
        let directory = owners.path().to_path_buf();
        let waiter = std::thread::spawn(move || {
            GateOwnerLocks::acquire(
                &directory,
                "unit",
                &paths,
                "s813 since=0",
                Duration::from_millis(100),
                waiter_lines.as_ref(),
                (directory.as_path(), Some(813)),
            )
            .unwrap()
        });
        // Polls every 250ms, reporting at once and then every 100ms of waiting.
        std::thread::sleep(Duration::from_millis(800));
        let waiting = crate::waiters::current_waiters(owners.path(), crate::clock::epoch_ms());
        drop(held);
        drop(waiter.join().unwrap());
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert_eq!(waiting[0].session_id, Some(813));
        assert_eq!(waiting[0].kind, crate::waiters::WAIT_GATE_OWNER_LOCK);
        assert!(
            waiting[0].holder.starts_with("held by session 812 for 3m1"),
            "{}",
            waiting[0].holder
        );
        assert!(
            crate::waiters::current_waiters(owners.path(), crate::clock::epoch_ms()).is_empty(),
            "a taken owner lock is no longer waited for"
        );

        let lines = lines.0.lock().unwrap().clone();
        assert!(
            lines.len() >= 3,
            "the wait was reported only {} time(s)",
            lines.len()
        );
        assert!(
            lines[0].starts_with("gate unit waiting for an owner lock held by session 812 for 3m1"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn an_owner_lock_without_a_recorded_holder_is_still_described() {
        let owners = tempfile::tempdir().unwrap();
        let path = owners.path().join("legacy.lock");
        std::fs::write(&path, b"").unwrap();
        assert_eq!(describe_owner_lock_holder(&path), "another gate run");
        std::fs::write(&path, b"p4242 since=nope").unwrap();
        assert_eq!(describe_owner_lock_holder(&path), "process 4242");
    }

    /// Allocate, record the directory name, and delete it again -- what a
    /// finished gate leaves behind for the next one on the same owner paths.
    fn released_broker_db_name(run_dir: &Path, seed: u64, owner_pid: u32) -> std::ffi::OsString {
        fastrand::seed(seed);
        let directory = isolated_broker_db_dir(run_dir, owner_pid).unwrap();
        directory.path().file_name().unwrap().to_owned()
    }

    /// The mechanism behind #430: fastrand has no OS entropy, so two workers
    /// seeded in the same clock tick draw the same tempfile names, and a
    /// deleted directory's name comes straight back.
    #[test]
    fn identical_seeds_repeat_the_same_broker_database_directory() {
        let run_dir = tempfile::tempdir().unwrap();
        assert_eq!(
            released_broker_db_name(run_dir.path(), 430, 100),
            released_broker_db_name(run_dir.path(), 430, 100),
        );
    }

    #[test]
    fn identically_seeded_workers_get_distinct_broker_database_directories() {
        let run_dir = tempfile::tempdir().unwrap();
        assert_ne!(
            released_broker_db_name(run_dir.path(), 430, 100),
            released_broker_db_name(run_dir.path(), 430, 200),
            "a second worker recreated the first worker's database directory"
        );
    }

    /// A failure that ends below the admission floor is host starvation; an
    /// unknown reading or one above the floor leaves the verdict alone (#288).
    #[test]
    fn only_a_failure_that_ends_below_the_floor_is_starvation() {
        use crate::disk_headroom::{DiskHeadroom, MIN_GATE_HEADROOM_INODES};
        let reading = |bytes, inodes| Some(DiskHeadroom { bytes, inodes });
        assert!(starved_after_start(None).is_none());
        assert!(starved_after_start(reading(crate::DEFAULT_GATE_HEADROOM_BYTES, None)).is_none());
        assert!(
            starved_after_start(reading(
                crate::DEFAULT_GATE_HEADROOM_BYTES,
                Some(MIN_GATE_HEADROOM_INODES)
            ))
            .is_none()
        );
        let note = starved_after_start(reading(1024, None)).unwrap();
        assert!(note.contains("host starvation"), "{note}");
        assert!(note.contains("0.0 GiB"), "{note}");
        // A build can run out of inodes with bytes to spare (#471).
        let note = starved_after_start(reading(
            crate::DEFAULT_GATE_HEADROOM_BYTES,
            Some(MIN_GATE_HEADROOM_INODES - 1),
        ))
        .unwrap();
        assert!(note.contains("free inodes fell to 99999"), "{note}");
    }

    #[test]
    fn the_environment_header_names_load_cpus_and_free_disk_or_says_unknown() {
        let known = GateEnvironment {
            load_avg_1m_start: Some(12.34),
            load_avg_1m_end: Some(3.0),
            cpu_count: Some(10),
            free_disk_bytes_start: Some(23 * 1024 * 1024 * 1024 + 400 * 1024 * 1024),
            free_disk_bytes_end: None,
        };
        assert_eq!(
            gate_environment_note(&known),
            "aethyme gate environment: load 1m 12.3/10 cpus, 23.4 GiB free\n"
        );
        // An unreadable value is stated as unknown, not as zero, and never
        // stops the header from being written.
        assert_eq!(
            gate_environment_note(&GateEnvironment::default()),
            "aethyme gate environment: load 1m unknown, free disk unknown\n"
        );
        assert!(
            gate_environment_note(&known).starts_with(crate::git::SUBPROCESS_PATH_NOTE_PREFIX),
            "the failure-tail renderer holds lines out by this prefix"
        );
    }

    #[test]
    fn this_platform_reports_load_and_cpus() {
        assert!(load_average_1m().is_some_and(|load| load >= 0.0));
        assert!(logical_cpu_count().is_some_and(|cpus| cpus >= 1));
    }

    #[test]
    fn bounded_native_owner_wait_defers_without_starting_a_command() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let gates = parse_gates("[[gate]]\nname='bounded'\ncommand='touch .gate-started'\ntimeout_seconds=1\ncache=false\n").unwrap();
        let checkout = GitRepo::discover(&root).unwrap();
        let mut store = BrokerStore::open(&root.join(".aethyme/broker.db")).unwrap();
        let changed = vec!["file.txt".to_string()];
        let selections = select_gates(&gates, &changed);
        let progress = Lines::default();
        let owners = running_dir(&root).join("owners");
        let held = GateOwnerLocks::acquire(
            &owners,
            "bounded",
            &selections[0].owner_paths,
            "another live native run",
            Duration::from_secs(1),
            &progress,
            (&root, None),
        )
        .unwrap();
        let start = Instant::now();
        let outcome = run_affected_bounded(
            &mut store,
            &root,
            &checkout,
            &gates,
            &changed,
            Duration::from_millis(150),
        )
        .unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "owner admission was not bounded"
        );
        assert_eq!(outcome.len(), 1);
        assert!(outcome[0].is_host_fault());
        assert_eq!(outcome[0].exit_code, None);
        assert!(!root.join(".gate-started").exists());
        drop(held);
        assert!(crate::waiters::current_waiters(&root, crate::clock::epoch_ms()).is_empty());
    }

    #[test]
    fn sustained_host_load_defers_without_spawning_and_retry_runs_after_recovery() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let gates = parse_gates(
            "[[gate]]\nname='heavy'\ncommand='touch .gate-started'\n\
             cost=3\nresource_wait_seconds=6\n",
        )
        .unwrap();
        let checkout = GitRepo::discover(&root).unwrap();
        let mut store = BrokerStore::open(&root.join(".aethyme/broker.db")).unwrap();
        let progress = Lines::default();
        let changed = vec!["file.txt".to_string()];
        let selections = select_gates(&gates, &changed);
        let host = SequencedAdmissionHost::new(vec![Some(crate::gate_admission::LoadSample {
            load_1m: 90.0,
            cpus: 10,
        })]);

        let deferred = run_selections(
            &mut store,
            &root,
            &checkout,
            selections,
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
        )
        .unwrap();

        assert_eq!(deferred.len(), 1);
        assert_eq!(deferred[0].status, GateStatus::Error);
        assert_eq!(
            deferred[0].failure_class,
            Some(GateFailureClass::ResourceContention)
        );
        assert!(deferred[0].is_host_fault());
        assert!(deferred[0].wait_duration_ms.is_some());
        assert!(!root.join(".gate-started").exists());
        let diagnostic = std::fs::read_to_string(deferred[0].log_path.as_ref().unwrap()).unwrap();
        assert!(diagnostic.contains("for 6s"), "{diagnostic}");
        assert!(diagnostic.contains("load 1m 90.0/10 cpus"), "{diagnostic}");
        assert!(diagnostic.contains("max 3.00"), "{diagnostic}");
        assert!(diagnostic.contains("retry"), "{diagnostic}");

        let selections = select_gates(&gates, &changed);
        let recovered_host = SequencedAdmissionHost::new(vec![
            Some(crate::gate_admission::LoadSample {
                load_1m: 90.0,
                cpus: 10,
            }),
            Some(crate::gate_admission::LoadSample {
                load_1m: 20.0,
                cpus: 10,
            }),
        ]);
        let retried = run_selections(
            &mut store,
            &root,
            &checkout,
            selections,
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &recovered_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
        )
        .unwrap();

        assert_eq!(retried.len(), 1);
        assert_eq!(retried[0].status, GateStatus::Pass);
        assert!(!retried[0].cached, "a deferred result must not be cached");
        assert!(root.join(".gate-started").exists());
    }

    #[test]
    fn assertion_failure_after_load_recovers_remains_a_gate_verdict() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let gates = parse_gates(
            "[[gate]]\nname='assertion'\ncommand='echo assertion-failed; exit 1'\n\
             cost=3\nresource_wait_seconds=6\n",
        )
        .unwrap();
        let checkout = GitRepo::discover(&root).unwrap();
        let mut store = BrokerStore::open(&root.join(".aethyme/broker.db")).unwrap();
        let changed = vec!["file.txt".to_string()];
        let host = SequencedAdmissionHost::new(vec![
            Some(crate::gate_admission::LoadSample {
                load_1m: 90.0,
                cpus: 10,
            }),
            Some(crate::gate_admission::LoadSample {
                load_1m: 20.0,
                cpus: 10,
            }),
        ]);

        let progress = Lines::default();
        let outcomes = run_selections(
            &mut store,
            &root,
            &checkout,
            select_gates(&gates, &changed),
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Fail);
        assert_eq!(
            outcomes[0].failure_class,
            Some(GateFailureClass::TestFailure)
        );
        assert!(!outcomes[0].is_host_fault());
    }

    fn pid_record(pgid: i32, start: Option<u64>) -> GatePidRecord {
        GatePidRecord {
            pgid,
            tree: "tree".to_string(),
            pid: Some(pgid),
            start,
            run: None,
            checkout: None,
        }
    }

    #[test]
    fn a_cancellation_that_cannot_be_recorded_is_an_error_and_keeps_the_pidfile() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refuse_gate_results BEFORE INSERT ON gate_results
                 BEGIN SELECT RAISE(ABORT, 'simulated gate result write failure'); END;",
            )
            .unwrap();
        let pidfile = running_dir(root.path()).join("7-slow.pid");
        std::fs::create_dir_all(pidfile.parent().unwrap()).unwrap();
        // pgid 1 is never signalled, so no real process group is touched.
        std::fs::write(&pidfile, pid_record(1, None).render()).unwrap();

        let error = cancel_obsolete_runs(&mut store, root.path(), 7, "current tree")
            .expect_err("a cancellation whose result was not recorded must not report success");

        assert!(
            error
                .to_string()
                .contains("simulated gate result write failure"),
            "the store's error must surface: {error}"
        );
        assert!(
            pidfile.exists(),
            "the pidfile must survive so a later pass can record the cancellation"
        );
    }

    #[test]
    fn the_callers_own_group_and_init_are_never_signalled() {
        for pgid in [-1, 0, 1] {
            assert_eq!(
                signal_target(&pid_record(pgid, Some(7)), Some(7)),
                Err(SignalRefusal::ReservedGroup(pgid))
            );
        }
    }

    #[test]
    fn a_reused_pid_is_not_signalled() {
        assert_eq!(
            signal_target(&pid_record(4242, Some(100)), Some(200)),
            Err(SignalRefusal::StartTimeMismatch {
                recorded: 100,
                live: 200
            })
        );
        assert_eq!(
            signal_target(&pid_record(4242, Some(100)), None),
            Err(SignalRefusal::ProcessGone)
        );
    }

    #[test]
    fn a_pidfile_without_a_start_time_is_not_signalled() {
        let legacy = GatePidRecord::parse("4242 abc123").unwrap();
        assert_eq!(legacy.pid, None);
        assert_eq!(legacy.start, None);
        assert_eq!(
            signal_target(&legacy, Some(100)),
            Err(SignalRefusal::UnrecordedStartTime)
        );
    }

    #[test]
    fn the_recorded_process_is_signalled() {
        assert_eq!(
            signal_target(&pid_record(4242, Some(100)), Some(100)),
            Ok(4242)
        );
    }

    #[test]
    fn a_pidfile_round_trips_and_stays_readable_by_two_field_readers() {
        let record = pid_record(4242, Some(99));
        let rendered = record.render();
        assert_eq!(GatePidRecord::parse(&rendered), Some(record));
        let mut legacy_reader = rendered.split_whitespace();
        assert_eq!(legacy_reader.next(), Some("4242"));
        assert_eq!(legacy_reader.next(), Some("tree"));
        let unknown = pid_record(4242, None);
        assert_eq!(GatePidRecord::parse(&unknown.render()), Some(unknown));
    }

    #[test]
    fn the_live_start_time_identifies_this_process() {
        let me = std::process::id() as i32;
        let first = process_start_time(me).expect("this process has a start time");
        assert_eq!(process_start_time(me), Some(first));
        assert_eq!(process_start_time(0), None);
    }

    #[test]
    fn linux_start_time_is_field_22_even_with_spaces_in_the_name() {
        let stat = "123 (a (weird) name) S 1 123 123 0 -1 4194560 100 0 0 0 \
                    5 6 0 0 20 0 1 0 987654 1000 10";
        assert_eq!(linux_stat_start_time(stat), Some(987_654));
        assert_eq!(linux_stat_start_time("garbage"), None);
    }

    #[test]
    fn a_gate_pidfile_is_published_whole_and_leaves_no_temporary() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("7-lint.pid");
        let record = pid_record(4242, Some(1));
        write_gate_pidfile(&path, &record).unwrap();
        assert_eq!(
            GatePidRecord::parse(&std::fs::read_to_string(&path).unwrap()),
            Some(record)
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_gate_evidence_refuses_a_fifo_owner_lock_without_waiting() {
        use std::os::unix::ffi::OsStrExt;

        let root = tempfile::tempdir().unwrap();
        let owners = running_dir(root.path()).join("owners");
        std::fs::create_dir_all(&owners).unwrap();
        let path = owners.join("gate.lock");
        let encoded = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `encoded` is a NUL-terminated path inside this live TempDir.
        assert_eq!(unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) }, 0);
        let pidfile = running_dir(root.path()).join("gate.pid");
        let encoded_pidfile = std::ffi::CString::new(pidfile.as_os_str().as_bytes()).unwrap();
        // SAFETY: `encoded_pidfile` is a NUL-terminated path inside this live TempDir.
        assert_eq!(unsafe { libc::mkfifo(encoded_pidfile.as_ptr(), 0o600) }, 0);

        let started = Instant::now();
        assert!(matches!(
            read_gate_pidfile_until(&pidfile, &mut || false),
            Ok(None)
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(matches!(
            read_gate_pidfile_until(&pidfile, &mut || true),
            Err(())
        ));

        let started = Instant::now();
        let evidence = running_gate_evidence_until(root.path(), || false, Some(8))
            .expect("the bounded inventory should complete");

        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(
            evidence
                .iter()
                .any(|item| { item.contains("gate owner lock gate.lock cannot be opened") })
        );
        assert!(
            evidence
                .iter()
                .any(|item| item.contains("gate pidfile gate.pid is unreadable"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn checked_session_gate_inventory_refuses_unknown_or_incomplete_evidence() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            Some(Vec::new())
        );
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || true, 8),
            None
        );
        std::fs::create_dir_all(running_dir(root.path())).unwrap();
        std::fs::write(running_dir(root.path()).join("7-check.pid"), "malformed").unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            None
        );
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 0),
            None
        );
        assert_eq!(
            checked_running_session_gates_until(root.path(), 8, || false, 8),
            Some(Vec::new()),
            "unrelated session records do not become a global blocker"
        );
        std::fs::remove_file(running_dir(root.path()).join("7-check.pid")).unwrap();
        std::fs::remove_dir(running_dir(root.path())).unwrap();
        std::fs::write(running_dir(root.path()), "not a directory").unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn checked_session_gate_inventory_rejects_symlinked_witness_directories_and_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(".aethyme/run")).unwrap();
        std::os::unix::fs::symlink("missing", running_dir(root.path())).unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            None
        );
        std::fs::remove_file(running_dir(root.path())).unwrap();
        std::fs::create_dir_all(running_dir(root.path())).unwrap();
        std::os::unix::fs::symlink("missing", running_dir(root.path()).join("7-check.pid"))
            .unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            None
        );
    }

    #[test]
    fn checked_gate_pid_parser_preserves_legacy_records_and_refuses_ambiguous_fields() {
        let checkout = encode_gate_checkout(Path::new("/work/checkout"));
        for valid in [
            "42 tree".to_string(),
            "42 tree 42 100".to_string(),
            "42 tree 42 100 run-id".to_string(),
            "42 tree 42 100 run-id -".to_string(),
            format!("42 tree 42 100 run-id {checkout}"),
        ] {
            assert!(parse_checked_gate_pid_record(&valid).is_some(), "{valid}");
        }
        for invalid in [
            "0 tree".to_string(),
            "-42 tree".to_string(),
            "1 tree".to_string(),
            "42 tree nope 100".to_string(),
            "42 tree 0 100".to_string(),
            "42 tree 42 nope".to_string(),
            "42 tree 42 100 run-id extra".to_string(),
            "42 tree 42 100 run-id +f".to_string(),
            format!("42 tree 42 100 run-id {checkout} extra"),
        ] {
            assert!(
                parse_checked_gate_pid_record(&invalid).is_none(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn a_pidfile_records_its_checkout_and_older_records_name_none() {
        let checkout = PathBuf::from("/work/with space/checkout-2");
        let record = GatePidRecord {
            checkout: Some(checkout.clone()),
            ..pid_record(4242, Some(99))
        };
        let rendered = record.render();
        assert_eq!(rendered.split_whitespace().count(), 6, "{rendered}");
        let parsed = GatePidRecord::parse(&rendered).unwrap();
        assert_eq!(parsed.checkout, Some(checkout));
        assert_eq!(parsed, record);
        // Older readers keep reading the fields they know.
        assert_eq!(rendered.split_whitespace().nth(4), Some("-"));
        // Five fields (an older binary) or an undecodable sixth: no checkout.
        assert_eq!(
            GatePidRecord::parse("42 tree 42 100 run").unwrap().checkout,
            None
        );
        assert_eq!(
            GatePidRecord::parse("42 tree 42 100 run zz")
                .unwrap()
                .checkout,
            None
        );
        assert_eq!(
            GatePidRecord::parse(&format!(
                "42 tree 42 100 run {}",
                encode_gate_checkout(Path::new("relative"))
            ))
            .unwrap()
            .checkout,
            None,
            "a relative path is not a checkout"
        );
    }

    #[test]
    fn an_owner_lock_holder_line_names_its_checkout_only_while_complete_and_current() {
        let checkout = Path::new("/work/checkout");
        let line = gate_owner_holder_record("s12-unit", 1, Some(checkout));
        assert_eq!(gate_owner_holder_session(&line), Some(12));
        assert_eq!(
            verified_gate_owner_holder_checkout(&line),
            Some(checkout.to_path_buf())
        );
        // Older readers still find the worker and `since=`.
        assert!(
            describe_owner_lock_holder_text(&line).starts_with("s12-unit for "),
            "{}",
            describe_owner_lock_holder_text(&line)
        );
        // An older binary's line, a line cut short mid-write, and no checkout.
        assert_eq!(
            verified_gate_owner_holder_checkout("s12-unit since=1"),
            None
        );
        assert_eq!(
            verified_gate_owner_holder_checkout(line.trim_end_matches(" end")),
            None
        );
        assert_eq!(
            verified_gate_owner_holder_checkout(&gate_owner_holder_record("s12-unit", 1, None)),
            None
        );
        // A holder process that is gone, or a PID now naming another process.
        let me = std::process::id() as i32;
        let start = process_start_time(me).unwrap();
        let hex = encode_gate_checkout(checkout);
        assert_eq!(
            verified_gate_owner_holder_checkout(&format!(
                "s12-unit since=1 pid={me} start={} checkout={hex} end",
                start + 1
            )),
            None
        );
        assert_eq!(
            verified_gate_owner_holder_checkout(&format!(
                "s12-unit since=1 pid={me} start=- checkout={hex} end"
            )),
            None
        );
        assert_eq!(
            verified_gate_owner_holder_checkout(&format!(
                "s12-unit since=1 pid={me} start={start} checkout={hex} checkout={hex} end"
            )),
            None,
            "an ambiguous line names no checkout"
        );
        assert_eq!(gate_owner_holder_session("p77-unit since=1"), None);
    }

    #[cfg(unix)]
    #[test]
    fn gate_witnesses_name_the_checkout_of_a_held_owner_lock_and_clear_it_on_release() {
        let root = tempfile::tempdir().unwrap();
        let owners = running_dir(root.path()).join("owners");
        let checkout = root.path().join("checkout");
        let paths = vec!["src/lib.rs".to_string()];
        let quiet = Lines::default();
        let held = GateOwnerLocks::acquire(
            &owners,
            "unit",
            &paths,
            &gate_owner_holder_record("s12-unit", 1, Some(&checkout)),
            Duration::from_secs(60),
            &quiet,
            (root.path(), Some(12)),
        )
        .unwrap();
        let witnesses = running_gate_witnesses_until(root.path(), || false, None).unwrap();
        assert_eq!(witnesses.len(), 1, "{witnesses:?}");
        assert_eq!(witnesses[0].session_id, Some(12));
        assert_eq!(
            witnesses[0].checkout,
            GateWitnessCheckout::Recorded(checkout.clone())
        );
        assert_eq!(
            running_gate_evidence(root.path()),
            vec![witnesses[0].evidence.clone()],
            "the plain scan reports the same witnesses"
        );
        let lock_file = std::fs::read_dir(&owners)
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().ends_with(".lock"))
            .unwrap()
            .path();
        drop(held);
        assert_eq!(
            std::fs::read_to_string(&lock_file).unwrap(),
            "",
            "a released lock keeps no holder line a later run could be mistaken for"
        );

        // An older binary's holder line: held, but owner unknown.
        let held = GateOwnerLocks::acquire(
            &owners,
            "unit",
            &paths,
            "s12-unit since=1",
            Duration::from_secs(60),
            &quiet,
            (root.path(), Some(12)),
        )
        .unwrap();
        let witnesses = running_gate_witnesses_until(root.path(), || false, None).unwrap();
        assert_eq!(witnesses.len(), 1, "{witnesses:?}");
        assert_eq!(witnesses[0].checkout, GateWitnessCheckout::Unknown);
        drop(held);
        assert!(
            running_gate_witnesses_until(root.path(), || false, None)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_partial_owner_lock_acquisition_clears_the_lines_it_wrote() {
        let root = tempfile::tempdir().unwrap();
        let owners = running_dir(root.path()).join("owners");
        let quiet = Lines::default();
        let checkout = root.path().join("checkout");
        // Hold the second scope's lock: the first is taken, the second times out.
        let blocker = GateOwnerLocks::acquire(
            &owners,
            "unit",
            &["b".to_string()],
            "s9-unit since=1",
            Duration::from_secs(60),
            &quiet,
            (root.path(), Some(9)),
        )
        .unwrap();
        let error = GateOwnerLocks::acquire_bounded(
            &owners,
            "unit",
            &["a".to_string(), "b".to_string()],
            &gate_owner_holder_record("s12-unit", 1, Some(&checkout)),
            Duration::from_secs(60),
            &quiet,
            (root.path(), Some(12)),
            Some(Instant::now() + Duration::from_millis(600)),
        )
        .err()
        .expect("the second lock times out");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        let first = gate_owner_lock_paths(&owners, "unit", &["a".to_string()]).remove(0);
        assert!(first.is_file(), "the first lock was taken");
        assert_eq!(
            std::fs::read_to_string(&first).unwrap(),
            "",
            "a lock released after a partial acquisition keeps no holder line"
        );
        drop(blocker);
    }

    #[cfg(unix)]
    #[test]
    fn the_session_inventory_reads_every_session_once_and_matches_the_single_session_read() {
        let root = tempfile::tempdir().unwrap();
        let run_dir = running_dir(root.path());
        let me = std::process::id() as i32;
        write_gate_pidfile(&run_dir.join("7-unit.pid"), &pid_record(me, None)).unwrap();
        std::fs::write(run_dir.join("8-unit.pid"), "malformed").unwrap();
        // Not session pidfiles: a leading zero, a non-numeric owner.
        std::fs::write(run_dir.join("07-unit.pid"), "malformed").unwrap();
        std::fs::write(run_dir.join("cargo-test.pid"), "malformed").unwrap();
        let inventory = checked_session_gate_inventory_all_until(root.path(), || false, 64)
            .expect("a stable directory reads");
        for session in [7, 8, 9] {
            assert_eq!(
                inventory.session(session),
                checked_running_session_gates_until(root.path(), session, || false, 64),
                "session {session}"
            );
        }
        assert_eq!(inventory.session(7), Some(vec!["unit".to_string()]));
        assert_eq!(inventory.session(8), None);
        assert_eq!(inventory.session(9), Some(Vec::new()));
        assert_eq!(inventory.session(0), None);
        assert_eq!(
            checked_session_gate_inventory_all_until(root.path(), || false, 2),
            None,
            "an exhausted entry budget is unknown"
        );
    }

    #[test]
    fn gate_witnesses_name_the_session_and_checkout_of_a_live_pidfile() {
        let root = tempfile::tempdir().unwrap();
        let run_dir = running_dir(root.path());
        let me = std::process::id() as i32;
        let checkout = PathBuf::from("/work/checkout");
        write_gate_pidfile(
            &run_dir.join("41-unit.pid"),
            &GatePidRecord {
                checkout: Some(checkout.clone()),
                ..pid_record(me, process_start_time(me))
            },
        )
        .unwrap();
        write_gate_pidfile(&run_dir.join("42-unit.pid"), &pid_record(me, None)).unwrap();
        std::fs::write(run_dir.join("43-unit.pid"), "malformed").unwrap();
        let witnesses = running_gate_witnesses_until(root.path(), || false, None).unwrap();
        let by_name = |name: &str| {
            witnesses
                .iter()
                .find(|witness| witness.evidence.contains(name))
                .unwrap_or_else(|| panic!("{name}: {witnesses:?}"))
        };
        assert_eq!(by_name("41-unit.pid").session_id, Some(41));
        assert_eq!(
            by_name("41-unit.pid").checkout,
            GateWitnessCheckout::Recorded(checkout)
        );
        assert_eq!(by_name("42-unit.pid").session_id, Some(42));
        assert_eq!(
            by_name("42-unit.pid").checkout,
            GateWitnessCheckout::Unknown
        );
        assert_eq!(by_name("43-unit.pid").session_id, None);
        assert_eq!(
            by_name("43-unit.pid").checkout,
            GateWitnessCheckout::Unknown
        );
        assert_eq!(gate_pidfile_session("cargo-test.pid"), None);
        assert_eq!(gate_pidfile_session("0-unit.pid"), None);
    }

    #[test]
    fn bounded_gate_evidence_treats_only_missing_directories_as_empty() {
        let root = tempfile::tempdir().unwrap();
        let run_dir = running_dir(root.path());

        assert_eq!(
            running_gate_evidence_until(root.path(), || false, Some(8)),
            Some(Vec::new()),
            "a positively absent run directory is empty"
        );

        std::fs::create_dir_all(run_dir.parent().unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            symlink("missing", &run_dir).unwrap();
            assert_eq!(
                running_gate_evidence_until(root.path(), || false, Some(8)),
                None,
                "a dangling run-directory symlink is not an absent directory"
            );
            std::fs::remove_file(&run_dir).unwrap();
        }
        std::fs::write(&run_dir, b"not a directory").unwrap();
        assert_eq!(
            running_gate_evidence_until(root.path(), || false, Some(8)),
            None,
            "an unreadable run directory makes the bounded inventory unknown"
        );

        std::fs::remove_file(&run_dir).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            symlink("missing", run_dir.join("owners")).unwrap();
            assert_eq!(
                running_gate_evidence_until(root.path(), || false, Some(8)),
                None,
                "a dangling owner-directory symlink is not an absent directory"
            );
            std::fs::remove_file(run_dir.join("owners")).unwrap();
        }
        std::fs::write(run_dir.join("owners"), b"not a directory").unwrap();
        assert_eq!(
            running_gate_evidence_until(root.path(), || false, Some(8)),
            None,
            "an unreadable owner directory makes the bounded inventory unknown"
        );
    }

    #[test]
    fn unbounded_gate_evidence_holds_cache_on_pidfile_read_error() {
        let root = tempfile::tempdir().unwrap();
        let run_dir = running_dir(root.path());
        std::fs::create_dir_all(&run_dir).unwrap();
        let pidfile = run_dir.join("gate.pid");
        std::fs::write(&pidfile, [0xff]).unwrap();

        let evidence = running_gate_evidence(root.path());
        assert!(
            evidence
                .iter()
                .any(|item| item == "gate pidfile gate.pid is unreadable"),
            "an unbounded read error must be evidence, not a panic: {evidence:?}"
        );
        assert_eq!(
            running_gate_evidence_until(root.path(), || false, Some(8)),
            None,
            "a bounded read error leaves the inventory incomplete"
        );
    }

    #[test]
    fn a_failing_gate_log_survives_a_later_pass_on_the_same_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("cargo-test-8b88ffbe-s509-cargo-test.log");

        // The failing run writes the shared name, then moves it aside.
        std::fs::write(&shared, "assertion failed: the evidence that matters\n").unwrap();
        let preserved = preserve_failed_gate_log(&shared, GateStatus::Fail);
        assert_ne!(
            preserved, shared,
            "a failing log must not keep the shared name"
        );
        assert!(
            !shared.exists(),
            "the shared name must be free for the next run"
        );

        // The re-run on the unchanged tree lands on the identical shared path.
        std::fs::write(&shared, "test result: ok. 701 passed\n").unwrap();
        let passing = preserve_failed_gate_log(&shared, GateStatus::Pass);

        assert_eq!(passing, shared, "a passing log keeps the shared name");
        assert_eq!(
            std::fs::read_to_string(&preserved).unwrap(),
            "assertion failed: the evidence that matters\n",
            "the pass overwrote the failure it contradicted"
        );
    }

    #[test]
    fn preserving_a_missing_log_reports_the_original_path() {
        let tmp = tempfile::tempdir().unwrap();
        let absent = tmp.path().join("cargo-test-deadbeef-s1-cargo-test.log");

        // A gate can fail before anything is written. The result still has to
        // name a path rather than lose the row to a rename error.
        assert_eq!(preserve_failed_gate_log(&absent, GateStatus::Fail), absent);
    }

    fn write_config(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(dir.join(GATES_CONFIG_RELPATH), body).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn dangling_config_twin_is_not_treated_as_missing_or_fallback() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        write_config(tmp.path(), "[[gate]]\nname='lint'\ncommand='true'\n");
        assert_eq!(load_gates(tmp.path()).unwrap().len(), 1);
        symlink("missing-target", tmp.path().join(".aethyme/gates.yaml")).unwrap();

        assert!(matches!(
            load_gates(tmp.path()),
            Err(GateConfigError::Config(_))
        ));
    }

    fn command_context<'a>(
        root: &'a Path,
        run_dir: &'a Path,
        log_path: &'a Path,
        environment: &'a GateEnvironment,
        progress: &'a Lines,
        broker_database: &'a std::cell::OnceCell<crate::GateBrokerDatabase>,
        run_labels: &'a crate::gate_debris::GateRunLabels,
    ) -> GateCommandContext<'a> {
        GateCommandContext {
            cwd: root,
            comparison_base: None,
            available_bytes: Some(u64::MAX),
            available_inodes: Some(u64::MAX),
            environment,
            log_path,
            run_dir,
            session_id: None,
            gate_name: "bounded-output",
            content_gate_v1: false,
            tree: "synthetic",
            worker_id: "bounded-output-test",
            owner_paths: &[],
            subprocess_path: None,
            configured_timeout_seconds: Some(10),
            timeout_seconds: Some(10),
            absolute_deadline: None,
            started: Instant::now(),
            progress,
            resources: None,
            managed_cache: None,
            broker_database,
            command_process_group: None,
            run_labels,
        }
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed in {dir:?}");
    }

    /// A repository with one commit, so `worktree add` has something to
    /// check out. No `origin` unless the caller adds one.
    fn init_repo(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        git_in(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("file.txt"), "fixture\n").unwrap();
        git_in(root, &["add", "-A"]);
        git_in(
            root,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ],
        );
    }

    /// #170: the whole point. A linked worktree is not a different
    /// repository, and a gate resource pool declared to serialise two
    /// workers has to reach both of them.
    #[test]
    fn an_origin_less_repository_keys_every_worktree_the_same() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let linked = tmp.path().join("linked");
        git_in(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                linked.to_str().unwrap(),
                "-b",
                "side",
            ],
        );

        let primary = repository_key(&GitRepo::discover(&root).unwrap());
        let worktree = repository_key(&GitRepo::discover(&linked).unwrap());

        assert_eq!(primary.1, RepositoryKeySource::MainCheckoutPath);
        assert_eq!(worktree.1, RepositoryKeySource::MainCheckoutPath);
        assert_eq!(
            primary.0, worktree.0,
            "a linked worktree must coordinate under its repository's key"
        );
    }

    /// The inverse hazard, which the old bare-directory-name material had
    /// and nobody filed: over-sharing. Two unrelated checkouts called `app`
    /// hashed to one key, so they would have shared one managed gate cache.
    #[test]
    fn two_origin_less_repositories_with_the_same_name_do_not_share_a_key() {
        let tmp = tempfile::tempdir().unwrap();
        let left = tmp.path().join("one").join("app");
        let right = tmp.path().join("two").join("app");
        init_repo(&left);
        init_repo(&right);

        let left_key = repository_key(&GitRepo::discover(&left).unwrap());
        let right_key = repository_key(&GitRepo::discover(&right).unwrap());

        assert_eq!(left_key.1, RepositoryKeySource::MainCheckoutPath);
        assert_ne!(
            left_key.0, right_key.0,
            "unrelated repositories sharing a directory name must not share a cache"
        );
    }

    /// A *relative* local-path origin is joined onto the resolving
    /// checkout's root, so it disagreed across worktrees for the same reason
    /// the missing-origin fallback did. #170 reported only the second.
    #[test]
    fn a_relative_local_origin_keys_every_worktree_the_same() {
        let tmp = tempfile::tempdir().unwrap();
        let upstream = tmp.path().join("upstream");
        init_repo(&upstream);
        let root = tmp.path().join("app");
        init_repo(&root);
        git_in(&root, &["remote", "add", "origin", "../upstream"]);
        // Deliberately at a different depth from `app`: a sibling would let
        // `../upstream` resolve to the same absolute path from both roots
        // and the test would pass against the unfixed code.
        let linked = tmp.path().join("nested").join("linked");
        git_in(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                linked.to_str().unwrap(),
                "-b",
                "side",
            ],
        );

        let primary = repository_key(&GitRepo::discover(&root).unwrap());
        let worktree = repository_key(&GitRepo::discover(&linked).unwrap());

        assert_eq!(primary.1, RepositoryKeySource::Origin);
        assert_eq!(worktree.1, RepositoryKeySource::Origin);
        assert_eq!(
            primary.0, worktree.0,
            "one origin is one repository, however the URL is spelled"
        );
    }

    /// An absolute origin was already worktree-independent. Asserted so the
    /// anchoring cannot quietly start deriving the key from a path in the
    /// case that was never broken -- that would rotate every real
    /// repository's gate cache.
    #[test]
    fn an_absolute_origin_still_keys_on_the_remote_and_not_the_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let left = tmp.path().join("here");
        let right = tmp.path().join("elsewhere");
        init_repo(&left);
        init_repo(&right);
        for root in [&left, &right] {
            git_in(
                root,
                &[
                    "remote",
                    "add",
                    "origin",
                    "https://example.invalid/org/app.git",
                ],
            );
        }

        let left_key = repository_key(&GitRepo::discover(&left).unwrap());
        let right_key = repository_key(&GitRepo::discover(&right).unwrap());

        assert_eq!(left_key.1, RepositoryKeySource::Origin);
        assert_eq!(
            left_key.0, right_key.0,
            "two clones of one remote are one repository"
        );
        assert_eq!(
            left_key.0,
            sha256_text("example.invalid/org/app"),
            "sanity: the key is still the origin coordination key"
        );
    }

    /// The `unwrap_or(repo)` anchor fallback. A repository that becomes
    /// unreadable between discovery and keying still yields a key: a gate
    /// coordinating under a degraded key beats a gate that cannot start.
    #[test]
    fn an_unreadable_repository_still_yields_a_key() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let repo = GitRepo::discover(&root).unwrap();
        std::fs::remove_dir_all(&root).unwrap();

        let (key, source) = repository_key(&repo);

        assert_eq!(source, RepositoryKeySource::MainCheckoutPath);
        assert!(!key.is_empty());
    }

    /// A broken build is not a failing test.
    ///
    /// The regression this pins: a test importing a symbol that had been
    /// renamed never compiled, so no assertion ever ran, yet the result was
    /// filed `Fail` / `TestFailure` -- indistinguishable in the record from a
    /// genuine behavioural failure. The repairs are different, and only the
    /// timing hinted at which one it was.
    #[test]
    fn a_build_that_never_compiled_is_not_a_test_failure() {
        let tmp = tempfile::tempdir().unwrap();

        let build_log = tmp.path().join("build.log");
        std::fs::write(
            &build_log,
            "error[E0432]: unresolved import `aethyme_broker::GraphImpactMode`\n             error: could not compile `aethyme-broker` (test \"gates_e2e\") due to 1 previous error\n",
        )
        .unwrap();
        let (status, class, _) = classify_gate_result(
            "cargo test --workspace",
            &build_log,
            Ok(GateCommandOutcome {
                timed_out: false,
                exit_code: Some(101),
                resource_error: None,
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
        );
        assert_eq!(status, GateStatus::Fail, "the diff is still at fault");
        assert_eq!(class, Some(GateFailureClass::BuildFailure));

        // A run that reached the tests and failed one keeps its old class.
        let test_log = tmp.path().join("test.log");
        std::fs::write(
            &test_log,
            "running 1 test\ntest result: FAILED. 0 passed; 1 failed\n",
        )
        .unwrap();
        let (status, class, _) = classify_gate_result(
            "cargo test --workspace",
            &test_log,
            Ok(GateCommandOutcome {
                timed_out: false,
                exit_code: Some(101),
                resource_error: None,
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
        );
        assert_eq!(status, GateStatus::Fail);
        assert_eq!(class, Some(GateFailureClass::TestFailure));
    }

    /// #168: the spawn error was the only account of why the gate produced no
    /// output, and the `Err` arm dropped it on the floor.
    ///
    /// Asserted against the log rather than the returned tuple, because the
    /// tuple was never the bug -- `Error` / `Environment` was already correct.
    /// What an operator got was a verdict with a cause that existed for one
    /// stack frame and was then discarded.
    /// A full disk is not a verdict on the diff, and a cargo gate is where it
    /// is most likely to be mistaken for one.
    ///
    /// The regression this pins: the log of a `cargo test` run whose *test*
    /// exhausted the volume carries no `target/` context, so the cargo-specific
    /// branch of the contention check ignored it and the run was classified
    /// `Fail` / `TestFailure`. A conclusive `Fail` is cached against the tree
    /// hash and replayed, so the tree stayed condemned until the row was
    /// deleted by hand.
    #[test]
    fn a_full_disk_is_contention_whatever_ran_into_it() {
        let tmp = tempfile::tempdir().unwrap();

        // The shape observed in the field: a test, not the build, hit the wall.
        let test_log = tmp.path().join("test.log");
        std::fs::write(
            &test_log,
            "running 6 tests\nredb: I/O error: No space left on device (os error 28)\n",
        )
        .unwrap();
        let (status, class, _) = classify_gate_result(
            "cargo test --workspace",
            &test_log,
            Ok(GateCommandOutcome {
                timed_out: false,
                exit_code: Some(101),
                resource_error: None,
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
        );
        assert_eq!(status, GateStatus::Error, "a full disk is not a verdict");
        assert_eq!(class, Some(GateFailureClass::ResourceContention));
        // An Error is never replayed as a cached verdict, which is what keeps
        // the tree from staying condemned.
        assert_eq!(cached_failure_class(status), None);

        // Still a test failure when the log says nothing about storage.
        let clean_log = tmp.path().join("clean.log");
        std::fs::write(&clean_log, "assertion failed: left == right\n").unwrap();
        let (status, class, _) = classify_gate_result(
            "cargo test --workspace",
            &clean_log,
            Ok(GateCommandOutcome {
                timed_out: false,
                exit_code: Some(101),
                resource_error: None,
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
        );
        assert_eq!(status, GateStatus::Fail);
        assert_eq!(class, Some(GateFailureClass::TestFailure));
    }

    #[test]
    fn a_gate_that_could_not_start_says_why_in_its_log() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("gate.log");
        // Created, so this test is only about the error surviving. Whether the
        // writer can create a missing log is the separate concern that
        // `a_headroom_refusal_reaches_a_log_that_does_not_exist_yet` owns.
        std::fs::write(&log_path, "").unwrap();

        let (status, class, exit) = classify_gate_result(
            "cargo test",
            &log_path,
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "sh: permission denied",
            )),
        );

        assert_eq!(status, GateStatus::Error);
        assert_eq!(class, Some(GateFailureClass::Environment));
        assert_eq!(exit, None);
        let log = std::fs::read_to_string(&log_path).expect("the diagnostic created the log");
        assert!(
            log.contains("sh: permission denied"),
            "the spawn error must survive into the log an operator reads: {log:?}"
        );
    }

    /// #167: the headroom refusal is raised *before* the log file is created,
    /// so an append-only write loses it a second time.
    ///
    /// This is the case that made the refusal unreachable in practice, and it
    /// is why the diagnostic writer creates rather than appends. The
    /// classification travels with it: a full disk is the same resource
    /// condition the running-gate arm reports, just caught early enough to
    /// refuse instead of letting cargo discover it as link failures.
    #[test]
    fn a_headroom_refusal_reaches_a_log_that_does_not_exist_yet() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("never-created.log");

        let (status, class, _) = classify_gate_result(
            "cargo test",
            &log_path,
            Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "gate refusing to start: 1.4 GiB free, 8.0 GiB required",
            )),
        );

        assert_eq!(status, GateStatus::Error);
        assert_eq!(
            class,
            Some(GateFailureClass::ResourceContention),
            "a full disk is a host resource condition, not a property of the code"
        );
        let log = std::fs::read_to_string(&log_path)
            .expect("the refusal must create the log it is the only content of");
        assert!(log.contains("1.4 GiB free"), "{log:?}");
    }

    fn command_outcome(exit_code: Option<i32>, timed_out: bool) -> GateCommandOutcome {
        GateCommandOutcome {
            exit_code,
            timed_out,
            resource_error: None,
            capture_error: None,
            first_output_ms: None,
            output_bytes: 0,
        }
    }

    /// The timeout line names a scaled deadline's configured value only when
    /// scaling raised it, and says `unavailable` for a load it could not read.
    #[test]
    fn timeout_diagnostic_names_the_scaled_deadline_and_both_loads() {
        let environment = GateEnvironment {
            load_avg_1m_start: Some(15.0),
            load_avg_1m_end: None,
            cpu_count: Some(10),
            free_disk_bytes_start: None,
            free_disk_bytes_end: None,
        };
        let at_timeout = crate::gate_admission::LoadSample {
            load_1m: 40.0,
            cpus: 10,
        };
        assert_eq!(
            format_gate_timeout_diagnostic(Some(300), 450, &environment, Some(at_timeout)),
            "aethyme gate timeout exceeded after 450s (configured 300s, scaled from start load); \
             host load at start: load 1m 15.0/10 cpus = 1.50 per cpu; \
             host load at timeout: load 1m 40.0/10 cpus = 4.00 per cpu\n"
        );

        let unmeasured = GateEnvironment {
            load_avg_1m_start: None,
            ..environment
        };
        assert_eq!(
            format_gate_timeout_diagnostic(Some(300), 300, &unmeasured, None),
            "aethyme gate timeout exceeded after 300s; host load at start: unavailable; \
             host load at timeout: unavailable\n"
        );
    }

    /// Only faults the broker observed itself may defer a submission: a gate
    /// that never started, a host resource error, the broker's own deadline,
    /// or running out of disk.
    #[test]
    fn faults_the_broker_observed_are_host_faults() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(&log, "").unwrap();

        let never_started: Result<GateCommandOutcome, std::io::Error> = Err(std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            "1.4 GiB free",
        ));
        assert!(observed_host_fault(&never_started, &log));
        assert!(observed_host_fault(&Ok(command_outcome(None, true)), &log));
        let mut resource = command_outcome(Some(1), false);
        resource.resource_error = Some("lease lost".into());
        assert!(observed_host_fault(&Ok(resource), &log));

        std::fs::write(&log, "error: No space left on device (os error 28)\n").unwrap();
        assert!(observed_host_fault(
            &Ok(command_outcome(Some(101), false)),
            &log
        ));
    }

    /// The command's log is the change's own test output, so text that merely
    /// looks like a host problem stays a verdict. Deferring it would ask the
    /// agent to resubmit unchanged code forever.
    #[test]
    fn host_looking_test_output_is_not_a_host_fault() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for (output, code) in [
            ("assertion failed: request timed out after 5s\n", 1),
            ("./scripts/check.sh: command not found\n", 127),
            ("thread panicked: database is locked\n", 101),
            ("", 124),
        ] {
            std::fs::write(&log, output).unwrap();
            let status = Ok(command_outcome(Some(code), false));
            let (_, class, _) =
                classify_gate_result("sh -c test", &log, Ok(command_outcome(Some(code), false)));
            assert!(
                class.is_some(),
                "{output:?} still gets a class for advisories"
            );
            if code == 124 {
                assert_eq!(class, Some(GateFailureClass::Timeout));
            }
            assert!(
                !observed_host_fault(&status, &log),
                "{output:?} (exit {code}) is the change's output, not a host fault"
            );
        }
        // A clean pass is never a host fault.
        assert!(!observed_host_fault(
            &Ok(command_outcome(Some(0), false)),
            &log
        ));
    }

    #[test]
    fn test_output_timeout_text_does_not_mark_the_gate_as_timed_out() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(
            &log,
            "✓ runProcess terminates timed out commands 72ms\nNo test suite found\n",
        )
        .unwrap();

        assert_eq!(
            classify_gate_result(
                "pnpm quality:test:changed",
                &log,
                Ok(command_outcome(Some(1), false)),
            ),
            (
                GateStatus::Fail,
                Some(GateFailureClass::TestFailure),
                Some(1)
            )
        );

        std::fs::write(&log, "").unwrap();
        assert_eq!(
            classify_gate_result(
                "pnpm quality:test:changed",
                &log,
                Ok(command_outcome(Some(1), true)),
            ),
            (GateStatus::Error, Some(GateFailureClass::Timeout), Some(1))
        );
    }

    /// The control: a gate that genuinely ran and failed must keep reporting a
    /// test failure, because that is the one verdict the tree-hash cache
    /// reuses. A fix for #167/#168 that reclassified real failures would make
    /// every gate re-run forever.
    #[test]
    fn a_gate_that_ran_and_failed_is_still_a_test_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("gate.log");
        std::fs::write(&log_path, "test result: FAILED. 1 failed\n").unwrap();

        let (status, class, exit) = classify_gate_result(
            "cargo test",
            &log_path,
            Ok(GateCommandOutcome {
                exit_code: Some(101),
                timed_out: false,
                resource_error: None,
                capture_error: None,
                first_output_ms: Some(12),
                output_bytes: 30,
            }),
        );

        assert_eq!(status, GateStatus::Fail);
        assert_eq!(class, Some(GateFailureClass::TestFailure));
        assert_eq!(exit, Some(101));
    }

    #[test]
    fn timeout_text_test_failures_keep_their_class_but_bypass_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("gate.log");
        std::fs::write(&log_path, "test result: FAILED. 1 failed\n").unwrap();
        let (status, failure_class, exit_code) = classify_gate_result(
            "cargo test",
            &log_path,
            Ok(command_outcome(Some(101), false)),
        );
        assert_eq!(status, GateStatus::Fail);
        assert_eq!(failure_class, Some(GateFailureClass::TestFailure));

        let gate = synthetic_gate("timeout-text", true, "cargo test");
        let tree_hash = "timeout-text-tree";
        let mut store = BrokerStore::open(&tmp.path().join("broker.db")).unwrap();
        let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        let cache_provenance = profile.provenance();
        store
            .record_gate_result_with_execution_profile(
                &NewGateResult {
                    gate_name: gate.name.clone(),
                    tree_hash: tree_hash.to_string(),
                    definition_hash: gate.definition_hash.clone(),
                    status,
                    failure_class,
                    exit_code,
                    duration_ms: Some(1),
                    wait_duration_ms: Some(0),
                    first_output_ms: Some(1),
                    output_bytes: Some(30),
                    log_path: Some(log_path.to_string_lossy().into_owned()),
                    session_id: None,
                },
                &crate::GateEnvironment::default(),
                Some(&cache_provenance),
            )
            .unwrap();
        let profile_digest = profile.digest().unwrap();
        assert!(
            store
                .cached_gate_result_for_execution_profile(
                    &gate.name,
                    tree_hash,
                    &gate.definition_hash,
                    profile_digest,
                )
                .unwrap()
                .is_some()
        );

        std::fs::write(&log_path, "Test timed out in 5000ms\n").unwrap();
        let (timeout_status, timeout_failure_class, timeout_exit_code) = classify_gate_result(
            "cargo test",
            &log_path,
            Ok(command_outcome(Some(101), false)),
        );
        assert_eq!(timeout_status, GateStatus::Fail);
        assert_eq!(timeout_failure_class, Some(GateFailureClass::TestFailure));
        let cache_bypass_reason = should_bypass_timeout_text_test_failure_cache(
            gate.cache,
            timeout_status,
            timeout_failure_class,
            &log_path,
        )
        .then_some(TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON);
        assert_eq!(
            cache_bypass_reason,
            Some(TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
        );
        store
            .record_gate_result_with_execution_profile_and_cache_bypass(
                &NewGateResult {
                    gate_name: gate.name.clone(),
                    tree_hash: tree_hash.to_string(),
                    definition_hash: gate.definition_hash.clone(),
                    status: timeout_status,
                    failure_class: timeout_failure_class,
                    exit_code: timeout_exit_code,
                    duration_ms: Some(1),
                    wait_duration_ms: Some(0),
                    first_output_ms: Some(1),
                    output_bytes: Some(28),
                    log_path: Some(log_path.to_string_lossy().into_owned()),
                    session_id: None,
                },
                &crate::GateEnvironment::default(),
                Some(&cache_provenance),
                cache_bypass_reason,
            )
            .unwrap();
        assert!(
            store
                .cached_gate_result_for_execution_profile(
                    &gate.name,
                    tree_hash,
                    &gate.definition_hash,
                    profile_digest,
                )
                .unwrap()
                .is_none()
        );
    }

    const FAILED_VITEST_WITH_ENVIRONMENT_TEXT: &str = " RUN  v4.1.11 /work/app\n\nstderr | a.test.ts\nEACCES: permission denied\n\n⎯⎯⎯ Failed Tests 1 ⎯⎯⎯\n\nAssertionError: expected 1 to be 2\n⎯⎯⎯[1/1]⎯\n\n Test Files  1 failed | 2 passed (3)\n      Tests  1 failed | 8 passed (9)\n   Start at  10:11:12\n   Duration  1.00s\n";

    fn classified(log: &Path, outcome: GateCommandOutcome) -> GateClassification {
        classify_gate_run("pnpm test", log, Ok(outcome))
    }

    #[test]
    fn completed_vitest_failure_outranks_environment_text_for_exit_1_only() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(&log, FAILED_VITEST_WITH_ENVIRONMENT_TEXT).unwrap();
        let environment = Some(GateFailureClass::Environment);
        for (code, status, class, flagged) in [
            (
                Some(1),
                GateStatus::Fail,
                Some(GateFailureClass::TestFailure),
                true,
            ),
            (Some(2), GateStatus::Error, environment, false),
            (Some(125), GateStatus::Error, environment, false),
            (Some(126), GateStatus::Error, environment, false),
            (Some(127), GateStatus::Error, environment, false),
            (Some(130), GateStatus::Error, environment, false),
            (
                Some(124),
                GateStatus::Error,
                Some(GateFailureClass::Timeout),
                false,
            ),
            // Never a verdict from a run that exited zero or was killed.
            (Some(0), GateStatus::Pass, None, false),
            (None, GateStatus::Cancelled, None, false),
        ] {
            let actual = classified(&log, command_outcome(code, false));
            assert_eq!(
                (
                    actual.status,
                    actual.failure_class,
                    actual.exit_code,
                    actual.environment_text_test_failure,
                ),
                (status, class, code.map(i64::from), flagged),
                "exit {code:?}"
            );
        }
    }

    #[test]
    fn incomplete_vitest_summary_keeps_the_environment_class() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for (from, to) in [
            ("(9)", "(10)"),
            ("1 failed | 8 passed (9)", "9 passed (9)"),
            ("   Duration  1.00s\n", ""),
            (
                "AssertionError: expected 1 to be 2",
                "sh: pg_ctl: command not found",
            ),
        ] {
            assert!(FAILED_VITEST_WITH_ENVIRONMENT_TEXT.contains(from));
            std::fs::write(&log, FAILED_VITEST_WITH_ENVIRONMENT_TEXT.replace(from, to)).unwrap();
            let actual = classified(&log, command_outcome(Some(1), false));
            assert_eq!(actual.status, GateStatus::Error, "{from:?}");
            assert_eq!(
                actual.failure_class,
                Some(GateFailureClass::Environment),
                "{from:?}"
            );
            assert!(!actual.environment_text_test_failure, "{from:?}");
        }
        // Without environment text it is an ordinary, unflagged test failure.
        std::fs::write(
            &log,
            FAILED_VITEST_WITH_ENVIRONMENT_TEXT.replace("permission denied", "refused"),
        )
        .unwrap();
        let actual = classified(&log, command_outcome(Some(1), false));
        assert_eq!(actual.failure_class, Some(GateFailureClass::TestFailure));
        assert!(!actual.environment_text_test_failure);
    }

    #[test]
    fn vitest_failure_never_overrides_explicit_infrastructure_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for (kind, expected) in [
            ("timeout", GateFailureClass::Timeout),
            ("capture", GateFailureClass::Environment),
            ("resource", GateFailureClass::ResourceContention),
            ("storage", GateFailureClass::ResourceContention),
            ("database", GateFailureClass::ResourceContention),
        ] {
            let extra = match kind {
                "storage" => "No space left on device\n",
                "database" => "database is locked\n",
                _ => "",
            };
            std::fs::write(
                &log,
                format!("{extra}{FAILED_VITEST_WITH_ENVIRONMENT_TEXT}"),
            )
            .unwrap();
            let mut outcome = command_outcome(Some(1), kind == "timeout");
            if kind == "capture" {
                outcome.capture_error = Some("incomplete pipe".into());
            }
            if kind == "resource" {
                outcome.resource_error = Some("lease lost".into());
            }
            let actual = classified(&log, outcome);
            assert_eq!(actual.status, GateStatus::Error, "{kind}");
            assert_eq!(actual.failure_class, Some(expected), "{kind}");
            assert!(!actual.environment_text_test_failure, "{kind}");
        }
    }

    #[test]
    fn environment_text_has_its_own_bypass_that_reads_no_log() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        let reason = |environment_text, early, cache| {
            test_failure_cache_bypass_reason(
                environment_text,
                early,
                cache,
                GateStatus::Fail,
                Some(GateFailureClass::TestFailure),
                &log,
            )
        };
        assert!(!log.exists());
        for early in [false, true] {
            for cache in [false, true] {
                assert_eq!(
                    reason(true, early, cache),
                    Some(ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
                );
            }
        }
        std::fs::write(&log, "Test timed out in 5000ms\n").unwrap();
        assert_eq!(
            reason(true, false, true),
            Some(ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
        );
        assert_eq!(
            reason(false, false, true),
            Some(TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
        );
        assert_eq!(reason(false, true, true), None);
        assert_eq!(reason(false, false, false), None);
        std::fs::write(&log, "permission denied\n").unwrap();
        assert_eq!(reason(false, false, true), None);
    }

    /// The same failure without environment text is the control.
    #[cfg(unix)]
    #[test]
    fn a_reclassified_failure_is_counted_and_never_reused() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        // The gate's own logs must not change the tree between the two runs.
        std::fs::create_dir_all(checkout_root.join(".git/info")).unwrap();
        std::fs::write(checkout_root.join(".git/info/exclude"), ".aethyme/\n").unwrap();
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        struct Quiet {
            early: bool,
        }
        impl GateProgressSink for Quiet {
            fn early_verification_cancelled(&self) -> Option<bool> {
                self.early.then_some(false)
            }
            fn report(&self, _line: &str) {}
        }
        for (name, environment_text, cache, early) in [
            ("reclassified", true, true, false),
            ("reclassified-uncached", true, false, false),
            ("reclassified-early", true, true, true),
            ("ordinary", false, true, false),
        ] {
            let output = if environment_text {
                FAILED_VITEST_WITH_ENVIRONMENT_TEXT.to_string()
            } else {
                FAILED_VITEST_WITH_ENVIRONMENT_TEXT.replace("permission denied", "refused")
            };
            let source = root.path().join(format!("{name}.txt"));
            std::fs::write(&source, output).unwrap();
            let mut store = BrokerStore::open(&root.path().join(format!("{name}.db"))).unwrap();
            let gate = synthetic_gate(name, cache, &format!("cat '{}'; exit 1", source.display()));
            let recorder = crate::phase_telemetry::Recorder::default();
            let mut run = || {
                let _installed = crate::phase_telemetry::install(recorder.clone());
                run_selections_with_profile_capture(
                    &mut store,
                    &checkout_root,
                    &checkout,
                    vec![Selection {
                        gate: &gate,
                        triggered_by: None,
                        owner_paths: Vec::new(),
                    }],
                    None,
                    CachePolicy::Use,
                    GateRuntimeContext {
                        fresh_checkout: false,
                        slot_handoff: None,
                        progress: &Quiet { early },
                        admission_host: &SequencedAdmissionHost::new(vec![None]),
                        deadline: None,
                        comparison_base: None,
                        storage: GateStorageLocations::default(),
                    },
                    |_, _| None,
                    |_, _, _, _| None,
                    |_, _| profile.clone(),
                )
                .unwrap()
                .remove(0)
            };
            let first = run();
            let second = run();
            assert_eq!(first.status, GateStatus::Fail, "{name}");
            assert_eq!(
                first.failure_class,
                Some(GateFailureClass::TestFailure),
                "{name}"
            );
            assert!(!first.is_host_fault(), "{name} is rejected, not deferred");
            assert_eq!(
                first.environment_text_test_failure, environment_text,
                "{name}"
            );
            // Serialized only when true.
            assert_eq!(
                serde_json::to_value(&first)
                    .unwrap()
                    .get("environment_text_test_failure")
                    .is_some(),
                environment_text,
                "{name}"
            );
            assert_eq!(second.status, GateStatus::Fail, "{name}");
            assert_eq!(second.cached, !environment_text, "{name}");
            let expected = environment_text.then_some(2);
            let (_, counts) = recorder.totals();
            for counter in [
                "gate_environment_text_test_failure",
                "gate_vitest_summary_parse",
            ] {
                assert_eq!(counts.get(counter).copied(), expected, "{name}: {counts:?}");
            }
            // Every stored row is cleared with the reason, or none is.
            let database =
                rusqlite::Connection::open(root.path().join(format!("{name}.db"))).unwrap();
            let cleared: Vec<Option<String>> = database
                .prepare("SELECT cleared_reason FROM gate_results ORDER BY id")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let reason = environment_text
                .then(|| ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON.to_string());
            assert!(!cleared.is_empty(), "{name}");
            assert!(cleared.iter().all(|stored| *stored == reason), "{name}");
            // Every store lookup, whatever identity it binds.
            assert_eq!(
                store
                    .cached_gate_result(&gate.name, &first.tree_hash)
                    .unwrap()
                    .is_some(),
                !environment_text,
                "{name}"
            );
            assert_eq!(
                store
                    .cached_gate_result_for_definition(
                        &gate.name,
                        &first.tree_hash,
                        &gate.definition_hash,
                    )
                    .unwrap()
                    .is_some(),
                !environment_text,
                "{name}"
            );
        }
    }

    /// An early verification cancelled between the command's exit and its
    /// classification stays cancelled, whatever the log says.
    #[cfg(unix)]
    #[test]
    fn cancellation_outranks_a_completed_vitest_failure() {
        /// Cancelled once the process named in the file has been reaped.
        struct CancelledAfterExit(PathBuf);
        impl GateProgressSink for CancelledAfterExit {
            fn early_verification_cancelled(&self) -> Option<bool> {
                let pid = std::fs::read_to_string(&self.0)
                    .ok()
                    .and_then(|text| text.trim().parse::<i32>().ok());
                // SAFETY: signal zero only probes the process.
                Some(pid.is_some_and(|pid| unsafe { libc::kill(pid, 0) } != 0))
            }
            fn report(&self, _line: &str) {}
        }
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let mut store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let source = root.path().join("output.txt");
        std::fs::write(&source, FAILED_VITEST_WITH_ENVIRONMENT_TEXT).unwrap();
        let pid = root.path().join("pid");
        let gate = synthetic_gate(
            "cancelled",
            true,
            &format!(
                "echo $$ > '{}'; cat '{}'; exit 1",
                pid.display(),
                source.display()
            ),
        );
        let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        let outcomes = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &CancelledAfterExit(pid),
                admission_host: &SequencedAdmissionHost::new(vec![None]),
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
            |_, _| profile.clone(),
        )
        .unwrap();
        assert_eq!(outcomes[0].exit_code, Some(1), "the command finished");
        assert_eq!(outcomes[0].status, GateStatus::Cancelled);
        assert_eq!(outcomes[0].failure_class, None);
        assert!(!outcomes[0].environment_text_test_failure);
    }

    const FAILED_TAP: &str = "TAP version 13\n# Subtest: computes a value\nnot ok 1 - computes a value\n  ---\n  error: assertion failed\n  ...\n1..1\n# tests 1\n# pass 0\n# fail 1\n# cancelled 0\n# skipped 0\n# todo 0\n";

    #[test]
    fn completed_tap_failure_disambiguates_exit_126_only() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(&log, FAILED_TAP).unwrap();
        for (code, status, class) in [
            (126, GateStatus::Fail, GateFailureClass::TestFailure),
            (127, GateStatus::Error, GateFailureClass::Environment),
        ] {
            assert_eq!(
                classify_gate_result("node --test", &log, Ok(command_outcome(Some(code), false))),
                (status, Some(class), Some(i64::from(code)))
            );
        }
    }

    #[test]
    fn tap_failure_never_overrides_explicit_infrastructure_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(&log, FAILED_TAP).unwrap();
        for kind in ["timeout", "capture", "resource"] {
            let mut outcome = command_outcome(Some(126), kind == "timeout");
            if kind == "capture" {
                outcome.capture_error = Some("incomplete pipe".into());
            }
            if kind == "resource" {
                outcome.resource_error = Some("lease lost".into());
            }
            let (status, class, _) = classify_gate_result("node --test", &log, Ok(outcome));
            assert_eq!(status, GateStatus::Error, "{kind}");
            assert_ne!(class, Some(GateFailureClass::TestFailure), "{kind}");
        }
    }

    #[test]
    fn tap_failure_preserves_environment_diagnostics() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for diagnostic in [
            "command not found",
            "not found on PATH",
            "executable file not found",
            "Permission denied",
            "cannot execute",
        ] {
            std::fs::write(&log, format!("{FAILED_TAP}# {diagnostic}\n")).unwrap();
            assert_eq!(
                classify_gate_result("node --test", &log, Ok(command_outcome(Some(126), false))),
                (
                    GateStatus::Error,
                    Some(GateFailureClass::Environment),
                    Some(126)
                ),
                "{diagnostic}"
            );
        }
    }

    #[test]
    fn tap_failure_requires_complete_consistent_report() {
        assert!(tap_failure_report(FAILED_TAP));
        assert!(tap_failure_report(&format!(
            "{FAILED_TAP}# duration_ms 1.5\n"
        )));
        for counter in [
            "tests 1",
            "pass 0",
            "fail 1",
            "cancelled 0",
            "skipped 0",
            "todo 0",
        ] {
            assert!(
                !tap_failure_report(&FAILED_TAP.replace(&format!("# {counter}\n"), "")),
                "omitted {counter}"
            );
        }
        for malformed in [
            format!("unrelated prefix\n{FAILED_TAP}"),
            format!("{FAILED_TAP}unrelated suffix\n"),
            format!("{FAILED_TAP}# unrelated suffix\n"),
            format!("{FAILED_TAP}# duration_ms NaN\n"),
            format!("{FAILED_TAP}# duration_ms 1\n# duration_ms 1\n"),
            format!("{FAILED_TAP}  indented suffix\n"),
            FAILED_TAP.replace("1..1", "1..1 garbage"),
            FAILED_TAP.replace("TAP version 13\n", ""),
            FAILED_TAP.replace("1..1\n", ""),
            FAILED_TAP.replace("1..1\n", "1..1\n1..1\n"),
            FAILED_TAP.replace("not ok 1", "not ok 2"),
            FAILED_TAP.replace("# fail 1", "# fail 2"),
            FAILED_TAP.replace("# pass 0", "# pass 0\n# pass 0"),
            FAILED_TAP.replace("# tests 1", "# tests 2"),
            FAILED_TAP.replace("# fail 1", "# fail 18446744073709551615"),
            FAILED_TAP.replace("not ok 1", "ok 1"),
            FAILED_TAP.replace("computes a value\n  ---", "computes a value # TODO\n  ---"),
            format!("{FAILED_TAP}Bail out! broken transport\n"),
        ] {
            assert!(!tap_failure_report(&malformed), "accepted {malformed:?}");
        }
    }

    #[test]
    fn successful_or_incomplete_tap_does_not_reclassify_exit_126() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for output in [
            "TAP version 13\nok 1 - pass\n1..1\n# tests 1\n# pass 1\n# fail 0\n",
            "TAP version 13\nnot ok 1 - assertion\n",
            "sh: ./check: Permission denied\n",
        ] {
            std::fs::write(&log, output).unwrap();
            assert_eq!(
                classify_gate_result("node --test", &log, Ok(command_outcome(Some(126), false))),
                (
                    GateStatus::Error,
                    Some(GateFailureClass::Environment),
                    Some(126)
                )
            );
        }
    }

    #[test]
    fn incomplete_pipe_capture_is_nonconclusive() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("gate.log");
        std::fs::write(&log_path, "gate command finished\n").unwrap();
        let command = Ok(GateCommandOutcome {
            exit_code: Some(0),
            timed_out: false,
            resource_error: None,
            capture_error: Some("gate output capture incomplete: pipe remained open".to_string()),
            first_output_ms: Some(1),
            output_bytes: 42,
        });
        assert!(observed_host_fault(&command, &log_path));
        let (status, class, exit) = classify_gate_result("sh -c gate", &log_path, command);
        assert_eq!(status, GateStatus::Error);
        assert_eq!(class, Some(GateFailureClass::Environment));
        assert_eq!(exit, Some(0));
        assert_eq!(cached_failure_class(status), None);
    }

    #[test]
    fn config_parses_sorts_cheap_first_and_rejects_bad_globs() {
        let tmp = tempfile::tempdir().unwrap();
        write_config(
            tmp.path(),
            r#"
[[gate]]
name = "pytest"
command = "pytest -q"
cost = 2
triggers = ["**/*.py"]
resource_ttl_seconds = 60
resource_wait_seconds = 15
timeout_seconds = 30

[gate.managed_cache]
key = "python-env"
max_bytes = 1048576

[[gate.resources]]
key = "database_port"
kind = "tcp_port"
start = 55000
end = 55999

[[gate]]
name = "lint"
command = "ruff check ."
cost = 1
triggers = ["**/*.py"]

[[gate]]
name = "always"
command = "true"
"#,
        );
        let gates = load_gates(tmp.path()).unwrap();
        assert_eq!(
            gates.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            vec!["always", "lint", "pytest"]
        );
        let pytest = gates.iter().find(|gate| gate.name == "pytest").unwrap();
        assert_eq!(pytest.resource_ttl_seconds, 60);
        assert_eq!(pytest.resource_wait_seconds, 15);
        assert_eq!(pytest.timeout_seconds, Some(30));
        assert_eq!(
            pytest.managed_cache,
            Some(ManagedGateCache {
                key: "python-env".into(),
                max_bytes: 1_048_576,
            })
        );
        assert_eq!(pytest.resources.len(), 1);
        assert!(matches!(
            pytest.resources[0].resource,
            crate::HostResourceKind::TcpPort {
                start: 55000,
                end: 55999
            }
        ));
        assert_eq!(pytest.definition_hash.len(), 64);

        write_config(
            tmp.path(),
            "[[gate]]\nname = \"bad\"\ncommand = \"x\"\ntriggers = [\"[\"]\n",
        );
        assert!(matches!(
            load_gates(tmp.path()),
            Err(GateConfigError::BadGlob { .. })
        ));

        write_config(
            tmp.path(),
            "[[gate]]\nname='bad-resource'\ncommand='x'\nresource_ttl_seconds=1\n\
             [[gate.resources]]\nkey='slot'\nkind='capacity'\npool='test'\nunits=1\nlimit=1\n",
        );
        assert!(matches!(
            load_gates(tmp.path()),
            Err(GateConfigError::BadResources { .. })
        ));

        for timeout in ["0", "-1", "'soon'"] {
            write_config(
                tmp.path(),
                &format!("[[gate]]\nname='bad-timeout'\ncommand='x'\ntimeout_seconds={timeout}\n"),
            );
            assert!(matches!(
                load_gates(tmp.path()),
                Err(GateConfigError::BadTimeout { .. })
            ));
        }
    }

    #[test]
    fn scope_manifest_is_deterministic_redacted_and_command_drift_bound() {
        let first = parse_gates(
            r#"
[[gate]]
name = "backend"
command = "SECRET_TOKEN=hidden /private/operator/run-tests"
cost = 3
triggers = ["backend/**", "Cargo.toml"]
cache = false
timeout_seconds = 300

[[gate.resources]]
key = "database_port"
kind = "tcp_port"
start = 55000
end = 55999
"#,
        )
        .unwrap();
        let first_manifest = gate_scope_manifest(&first);
        let repeated = gate_scope_manifest(&first);
        assert_eq!(first_manifest, repeated);
        verify_gate_scope_manifest(&first_manifest).unwrap();
        assert_eq!(
            first_manifest.schema_version,
            GATE_SCOPE_MANIFEST_SCHEMA_VERSION
        );
        assert!(!first_manifest.semantic_advice.enforced);
        assert_eq!(first_manifest.gates[0].name, "backend");
        assert_eq!(first_manifest.gates[0].triggers[0], "backend/**");
        assert_eq!(first_manifest.gates[0].timeout_seconds, Some(300));

        let encoded = serde_json::to_string(&first_manifest).unwrap();
        assert!(!encoded.contains("SECRET_TOKEN"), "{encoded}");
        assert!(!encoded.contains("/private/operator"), "{encoded}");
        assert!(!encoded.contains("run-tests"), "{encoded}");

        let second = parse_gates(
            r#"
[[gate]]
name = "backend"
command = "different-command"
cost = 3
triggers = ["backend/**", "Cargo.toml"]
cache = false
timeout_seconds = 301

[[gate.resources]]
key = "database_port"
kind = "tcp_port"
start = 55000
end = 55999
"#,
        )
        .unwrap();
        assert_ne!(
            first_manifest.manifest_sha256,
            gate_scope_manifest(&second).manifest_sha256
        );

        let mut newer = first_manifest.clone();
        newer.schema_version += 1;
        assert!(matches!(
            verify_gate_scope_manifest(&newer),
            Err(GateScopeError::UnsupportedManifestSchema { .. })
        ));
        let mut corrupted = first_manifest.clone();
        corrupted.gates[0].triggers.push("other/**".into());
        assert!(matches!(
            verify_gate_scope_manifest(&corrupted),
            Err(GateScopeError::ManifestDigestMismatch)
        ));
        let mut unknown = serde_json::to_value(&first_manifest).unwrap();
        unknown["unexpected"] = serde_json::json!(true);
        assert!(serde_json::from_value::<GateScopeManifest>(unknown).is_err());
    }

    #[test]
    fn source_refresh_advances_tree_files_and_never_leaves_the_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = tmp.path().join("checkout");
        let outside = tmp.path().join("outside.rs");
        std::fs::create_dir_all(checkout.join("src")).unwrap();
        std::fs::write(checkout.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
        std::fs::write(&outside, "fn outside() {}\n").unwrap();
        std::os::unix::fs::symlink(&outside, checkout.join("linked.rs")).unwrap();
        let past = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        for path in [checkout.join("src/lib.rs"), outside.clone()] {
            std::fs::File::open(&path)
                .unwrap()
                .set_modified(past)
                .unwrap();
        }
        let now = UNIX_EPOCH + Duration::from_secs(2_000_000_000);

        let refreshed = refresh_source_mtimes(
            &checkout,
            &[
                "src/lib.rs".into(),
                "linked.rs".into(),
                "deleted-in-worktree.rs".into(),
            ],
            now,
        )
        .unwrap();

        assert_eq!(refreshed, 1);
        let modified = |path: &Path| std::fs::metadata(path).unwrap().modified().unwrap();
        assert_eq!(modified(&checkout.join("src/lib.rs")), now);
        assert_eq!(
            modified(&outside),
            past,
            "a symlinked source must not reach outside the tree under test"
        );
        assert_eq!(
            std::fs::read_to_string(checkout.join("src/lib.rs")).unwrap(),
            "pub fn a() {}\n"
        );
    }

    /// Over its ceiling, a cargo target first loses the build units a newer
    /// generation superseded; it is rotated only when that is not enough, so
    /// the next build keeps the units it uses.
    #[test]
    fn managed_cache_over_its_ceiling_prunes_superseded_units_before_rotating() {
        for deferred_deletion in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let host_state = tmp.path().join("state");
            let directory = tmp.path().join("gates/repository/cargo");
            let profile = directory.join("debug");
            write_unit_generations(&profile);
            let policy = ManagedGateCache {
                key: "cargo".into(),
                max_bytes: 1_000,
            };

            let runtime = prepare_managed_gate_cache_in(
                Some(&policy),
                "repository",
                &StderrGateProgressSink,
                "test",
                tmp.path(),
                deferred_deletion.then_some(host_state.as_path()),
            )
            .unwrap()
            .unwrap();

            assert_eq!(runtime.provenance.bytes_before, 1_202);
            assert!(!runtime.provenance.rotated_before_run);
            assert!(!profile.join("deps/libwork-aaaaaaaaaaaaaaaa.rlib").exists());
            assert!(profile.join("deps/libwork-bbbbbbbbbbbbbbbb.rlib").exists());
            assert!(
                profile
                    .join(".fingerprint/work-bbbbbbbbbbbbbbbb/lib-work")
                    .exists()
            );
            // Staged in the host cache root for the storage worker, or
            // deleted inline when that worker is off.
            let staging: Vec<_> = std::fs::read_dir(tmp.path())
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(".aethyme-storage-evicting-"))
                .collect();
            // A deferred prune also records its size beside the staging
            // directory, for `broker status` and the worker.
            assert_eq!(
                staging.len(),
                2 * usize::from(deferred_deletion),
                "{staging:?}"
            );
            if deferred_deletion {
                let staged = crate::storage_ledger::check::staged_deletions(tmp.path());
                assert_eq!(staged.len(), 1, "{staged:?}");
                assert_eq!(staged[0].bytes, Some(601), "{staged:?}");
            }
            assert_eq!(
                std::fs::read_to_string(directory.join(PRUNED_UNITS_MARKER)).unwrap(),
                "debug/.fingerprint/work-aaaaaaaaaaaaaaaa"
            );
        }
    }

    fn write_unit_generations(profile: &Path) {
        let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let write = |path: &Path, bytes: usize, seconds: u64| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![0_u8; bytes]).unwrap();
            let when = base + Duration::from_secs(seconds);
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(
                    std::fs::FileTimes::new()
                        .set_modified(when)
                        .set_accessed(when),
                )
                .unwrap();
        };
        for (hash, seconds) in [("aaaaaaaaaaaaaaaa", 10), ("bbbbbbbbbbbbbbbb", 100)] {
            write(
                &profile.join(format!(".fingerprint/work-{hash}/lib-work")),
                1,
                seconds,
            );
            write(
                &profile.join(format!("deps/libwork-{hash}.rlib")),
                600,
                seconds,
            );
        }
    }

    /// A gate counts, after its build, the units cargo rebuilt with a pruned
    /// hash, so a misjudged access time shows up in the metrics.
    #[test]
    fn the_build_after_a_prune_counts_units_rebuilt_with_a_pruned_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let directory = tmp.path().join("gates/repository/cargo");
        let profile = directory.join("debug");
        write_unit_generations(&profile);
        let policy = ManagedGateCache {
            key: "cargo".into(),
            max_bytes: 1_000,
        };
        prepare_managed_gate_cache_in(
            Some(&policy),
            "repository",
            &StderrGateProgressSink,
            "test",
            tmp.path(),
            None,
        )
        .unwrap()
        .unwrap();
        // This gate's build rebuilds the pruned generation.
        std::fs::create_dir_all(profile.join(".fingerprint/work-aaaaaaaaaaaaaaaa")).unwrap();

        let recorder = crate::phase_telemetry::Recorder::default();
        let rebuilt = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            count_units_rebuilt_after_prune(&directory)
        };

        assert_eq!(rebuilt, Some(1));
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("managed_cache_prune_rebuilt_unit"),
            Some(&1),
            "{counts:?}"
        );
        assert_eq!(
            recorder.attachments()["managed_cache_prune"]["rebuilt_after_previous_prune"],
            1
        );
        assert!(!directory.join(PRUNED_UNITS_MARKER).exists());
        assert_eq!(count_units_rebuilt_after_prune(&directory), None);
    }

    /// Finding (a) of #2041: a prune the storage worker recorded between
    /// gates survives the next gate's preparation (nothing was built since
    /// it), and that gate's build is what gets counted.
    #[test]
    fn a_worker_prune_record_is_counted_after_the_next_build_not_before_it() {
        let tmp = tempfile::tempdir().unwrap();
        let directory = tmp.path().join("gates/repository/cargo");
        let profile = directory.join("debug");
        write_unit_generations(&profile);
        let policy = ManagedGateCache {
            key: "cargo".into(),
            max_bytes: u64::MAX,
        };
        // What the worker staged (it renamed the unit away).
        std::fs::remove_dir_all(profile.join(".fingerprint/work-aaaaaaaaaaaaaaaa")).unwrap();
        append_pruned_units(
            &directory,
            &["debug/.fingerprint/work-aaaaaaaaaaaaaaaa".into()],
        );
        prepare_managed_gate_cache_in(
            Some(&policy),
            "repository",
            &StderrGateProgressSink,
            "test",
            tmp.path(),
            None,
        )
        .unwrap()
        .unwrap();
        assert!(
            directory.join(PRUNED_UNITS_MARKER).exists(),
            "the record waits for a build"
        );
        // The gate's build rebuilds it.
        std::fs::create_dir_all(profile.join(".fingerprint/work-aaaaaaaaaaaaaaaa")).unwrap();
        assert_eq!(count_units_rebuilt_after_prune(&directory), Some(1));
        // A later prune adds to a record no build has counted yet.
        append_pruned_units(
            &directory,
            &["debug/.fingerprint/a-1111111111111111".into()],
        );
        append_pruned_units(
            &directory,
            &["debug/.fingerprint/b-2222222222222222".into()],
        );
        assert_eq!(
            std::fs::read_to_string(directory.join(PRUNED_UNITS_MARKER)).unwrap(),
            "debug/.fingerprint/a-1111111111111111\ndebug/.fingerprint/b-2222222222222222"
        );
    }

    #[test]
    fn missing_managed_cache_is_measured_as_empty_before_creation() {
        let tmp = tempfile::tempdir().unwrap();
        let policy = ManagedGateCache {
            key: "cargo".into(),
            max_bytes: 3,
        };
        let directory = tmp.path().join("gates/repository/cargo");
        assert!(!directory.exists());

        let runtime = prepare_managed_gate_cache_in(
            Some(&policy),
            "repository",
            &StderrGateProgressSink,
            "test",
            tmp.path(),
            None,
        )
        .unwrap()
        .unwrap();

        assert_eq!(runtime.provenance.bytes_before, 0);
        assert_eq!(runtime.provenance.inodes_before, 0);
        assert!(!runtime.provenance.rotated_before_run);
        assert!(runtime.directory.is_dir());
    }

    #[test]
    fn managed_cache_rotates_only_its_broker_owned_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let policy = ManagedGateCache {
            key: "cargo".into(),
            max_bytes: 3,
        };
        let directory = tmp.path().join("gates/repository/cargo");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("large"), b"1234").unwrap();

        let runtime = prepare_managed_gate_cache_in(
            Some(&policy),
            "repository",
            &StderrGateProgressSink,
            "test",
            tmp.path(),
            None,
        )
        .unwrap()
        .unwrap();

        assert!(runtime.provenance.rotated_before_run);
        assert_eq!(runtime.provenance.bytes_before, 4);
        assert!(runtime.directory.is_dir());
        assert!(!runtime.directory.join("large").exists());
        assert_eq!(
            std::fs::read_dir(tmp.path().join("gates/repository"))
                .unwrap()
                .count(),
            1
        );
    }

    #[test]
    fn explicit_only_gates_are_available_but_never_automatically_selected() {
        let gates = parse_gates(
            r#"
            [[gate]]
            name = "light"
            command = "true"
            triggers = ["**"]
            [[gate]]
            name = "build"
            command = "true"
            explicit_only = true
        "#,
        )
        .unwrap();
        let selected = select_gates(&gates, &["src/main.rs".into()]);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].gate.name, "light");
        let manifest = gate_scope_manifest(&gates);
        assert!(
            manifest
                .gates
                .iter()
                .find(|gate| gate.name == "build")
                .unwrap()
                .explicit_only
        );
        verify_gate_scope_manifest(&manifest).unwrap();
        assert!(
            parse_gates("[[gate]]\nname = 'bad'\ncommand = 'true'\nexplicit_only = 'yes'\n")
                .is_err()
        );
    }

    #[test]
    fn selection_matrix_docs_only_diff_runs_no_test_gates() {
        let tmp = tempfile::tempdir().unwrap();
        write_config(
            tmp.path(),
            r#"
[[gate]]
name = "pytest"
command = "pytest -q"
triggers = ["**/*.py", "pyproject.toml"]

[[gate]]
name = "cargo"
command = "cargo test"
triggers = ["**/*.rs", "**/Cargo.toml"]
"#,
        );
        let gates = load_gates(tmp.path()).unwrap();

        // Docs-only diff → zero gates.
        assert!(select_gates(&gates, &["docs/guide.md".into()]).is_empty());

        // Python diff → pytest only, and --why knows which file.
        let selections = select_gates(
            &gates,
            &[
                "src/auth.py".into(),
                "tests/test_auth.py".into(),
                "README.md".into(),
            ],
        );
        assert_eq!(selections.len(), 1);
        assert_eq!(selections[0].gate.name, "pytest");
        assert_eq!(selections[0].triggered_by.as_deref(), Some("src/auth.py"));
        assert_eq!(
            selections[0].owner_paths,
            vec!["src/auth.py".to_string(), "tests/test_auth.py".to_string()]
        );

        // Nested Cargo.toml matches the rooted-glob form.
        let selections = select_gates(&gates, &["crates/x/Cargo.toml".into()]);
        assert_eq!(selections.len(), 1);
        assert_eq!(selections[0].gate.name, "cargo");
    }

    /// One verification slot, one long build holding the shared cache, two
    /// submits. The first needs that cache and must wait for it; the second
    /// needs no host resource at all. The first gives its slot back while it
    /// waits, so the second verifies at once instead of queueing behind a wait
    /// it has no part in. Before the handoff the first held the slot for its
    /// whole resource wait (here 120 s), and the second's 20 s attempt to get
    /// a slot failed.
    #[test]
    fn a_submit_waiting_for_a_held_cache_lease_leaves_its_slot_to_one_needing_none() {
        const NAMESPACE: &str = "handoff-merge-sim";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let resource_db = owner.path().join("host-state/resources.db");
        let storage = GateStorageLocations::Captured {
            host_resource_db_path: Some(resource_db.clone()),
            host_cache_dir: Some(owner.path().join("cache")),
        };

        let (materialized, cache_owner) = std::sync::mpsc::channel();
        let (build_holds_cache, held) = std::sync::mpsc::channel::<()>();
        let waiter = std::thread::spawn({
            let root = root.clone();
            let commit = commit.clone();
            let database = owner.path().join("waiter.db");
            let storage = storage.clone();
            move || {
                let root_plan = crate::verification::default_worktree_root_plan(&root);
                let mut slot =
                    crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
                        &root,
                        NAMESPACE,
                        1,
                        &root_plan,
                        Duration::from_secs(1),
                        &mut |_, _| false,
                    )
                    .unwrap();
                let checkout = slot
                    .as_mut()
                    .unwrap()
                    .materialize(&GitRepo::discover(&root).unwrap(), &commit)
                    .unwrap();
                // The cache is keyed by the repository the gate resolves from
                // its own checkout; the build holds exactly that key.
                materialized
                    .send(git_origin_fingerprint(&checkout))
                    .unwrap();
                held.recv().unwrap();
                let mut gate = synthetic_gate("cached-build", false, "touch .built");
                gate.managed_cache = Some(ManagedGateCache {
                    key: "shared-build".into(),
                    max_bytes: 1024 * 1024,
                });
                gate.resource_wait_seconds = 120;
                let mut store = BrokerStore::open(&database).unwrap();
                let progress = Lines::default();
                let host = SequencedAdmissionHost::new(vec![None]);
                let handoff = crate::verification::PooledSlotHandoff::new(
                    &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
                );
                let outcomes = run_selections_with_admission(
                    &mut store,
                    &root,
                    &checkout,
                    vec![Selection {
                        gate: &gate,
                        triggered_by: None,
                        owner_paths: Vec::new(),
                    }],
                    None,
                    CachePolicy::Bypass,
                    GateRuntimeContext {
                        fresh_checkout: true,
                        progress: &progress,
                        admission_host: &host,
                        deadline: None,
                        comparison_base: None,
                        storage,
                        slot_handoff: Some(&handoff),
                    },
                    |_, _| None,
                    |_, _, _, _| None,
                );
                let counts = handoff.counts();
                let held_at_the_end = slot.is_some();
                let lines = progress.0.into_inner().unwrap();
                (outcomes, counts, held_at_the_end, lines)
            }
        });

        // The long build: it holds the managed cache the first submit needs.
        let repository = cache_owner
            .recv_timeout(Duration::from_secs(60))
            .expect("the first submit took its slot");
        let mut coordinator = crate::HostResourceCoordinator::open(&resource_db).unwrap();
        let build = coordinator
            .acquire(&crate::HostResourceRequest {
                schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
                request_id: "long-build".into(),
                repository: repository.clone(),
                worktree_fingerprint: "long-build".into(),
                run_id: "long-build".into(),
                ttl_seconds: 300,
                holder_pid: Some(std::process::id()),
                resources: vec![crate::HostResourceRequirement {
                    key: "managed_cache".into(),
                    resource: crate::HostResourceKind::ExclusiveKey {
                        name: managed_cache_lease_name(&repository, "shared-build"),
                    },
                }],
            })
            .unwrap();
        build_holds_cache.send(()).unwrap();

        // The second submit: no host resource, only a slot.
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |waited, _| waited >= Duration::from_secs(20),
        )
        .unwrap()
        .expect("a submit waiting for a cache lease kept the only verification slot");
        let checkout = slot
            .materialize(&GitRepo::discover(&root).unwrap(), &commit)
            .unwrap();
        let gate = synthetic_gate("plain-check", false, "true");
        let mut store = BrokerStore::open(&owner.path().join("second.db")).unwrap();
        let progress = Lines::default();
        let host = SequencedAdmissionHost::new(vec![None]);
        let outcomes = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: true,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: storage.clone(),
                slot_handoff: None,
            },
            |_, _| None,
            |_, _, _, _| None,
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        if waiter.is_finished() {
            let (outcomes, counts, _, lines) = waiter.join().unwrap();
            let build_lease = coordinator.renew(
                &build.lease.lease_id,
                build.lease.generation,
                &build.ownership_token,
                300,
            );
            panic!(
                "the first submit stopped waiting for the cache the build holds: \
                 {outcomes:?}, handoffs {counts:?}, progress {lines:#?}, \
                 build lease now {build_lease:?}"
            );
        }
        drop(slot);

        // The build finishes; the first submit takes the cache, a slot, and runs.
        coordinator
            .release(
                &build.lease.lease_id,
                build.lease.generation,
                &build.ownership_token,
            )
            .unwrap();
        let (outcomes, counts, held_at_the_end, lines) = waiter.join().unwrap();
        let outcomes = outcomes.unwrap_or_else(|error| panic!("{error}: {lines:#?}"));
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass, "{outcomes:?}");
        assert!(outcomes[0].resource_lease.is_some());
        assert_eq!(counts, (1, 1), "one release and one re-acquire");
        assert!(
            lines
                .iter()
                .any(|line| line.contains("cached-build must wait (resources)")),
            "the held cache, not load or owner locks, released the slot: {lines:#?}"
        );
        assert!(
            held_at_the_end,
            "the slot taken again is the caller's to clean up"
        );
    }

    /// Gives its slot back like the pooled handoff, but re-acquires a checkout
    /// of another commit: the gate must refuse it rather than run a tree it
    /// never judged.
    struct WrongTreeHandoff {
        root: PathBuf,
        other_commit: String,
        original: std::cell::RefCell<Option<crate::verification::ExactTreeVerificationSlot>>,
        reacquired: std::cell::RefCell<Option<crate::verification::ExactTreeVerificationSlot>>,
    }

    impl VerificationSlotHandoff for WrongTreeHandoff {
        fn release(&self, _store: &BrokerStore) {
            drop(self.original.borrow_mut().take());
        }

        fn reacquire(
            &self,
            _keepalive: &mut dyn FnMut(),
        ) -> Result<Option<GitRepo>, crate::broker::BrokerOpError> {
            let mut slot =
                crate::verification::ExactTreeVerificationSlot::acquire(&self.root, "wrong-tree")?;
            let checkout = slot.materialize(&GitRepo::discover(&self.root)?, &self.other_commit)?;
            *self.reacquired.borrow_mut() = Some(slot);
            Ok(Some(checkout))
        }
    }

    fn loaded_then_calm_host() -> SequencedAdmissionHost {
        SequencedAdmissionHost::new(vec![
            Some(crate::gate_admission::LoadSample {
                load_1m: 50.0,
                cpus: 10,
            }),
            Some(crate::gate_admission::LoadSample {
                load_1m: 1.0,
                cpus: 10,
            }),
        ])
    }

    /// A gate that gave its slot back for host load runs only in a checkout
    /// of the tree it was admitted with; a re-acquired checkout of anything
    /// else is refused before the command starts.
    #[test]
    fn a_reacquired_checkout_of_another_tree_is_refused_before_the_gate_runs() {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let admitted = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        std::fs::write(root.join("file.txt"), "another tree\n").unwrap();
        git_in(&root, &["add", "-A"]);
        git_in(
            &root,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "another tree",
            ],
        );
        let other = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let mut slot =
            crate::verification::ExactTreeVerificationSlot::acquire(&root, "admitted-tree")
                .unwrap();
        let checkout = slot
            .materialize(&GitRepo::discover(&root).unwrap(), &admitted)
            .unwrap();
        let handoff = WrongTreeHandoff {
            root: root.clone(),
            other_commit: other,
            original: std::cell::RefCell::new(Some(slot)),
            reacquired: std::cell::RefCell::new(None),
        };
        let mut gate = synthetic_gate("loaded", false, "touch ran");
        gate.max_load_per_cpu = Some(1.0);
        gate.resource_wait_seconds = 60;
        let mut store = BrokerStore::open(&owner.path().join("broker.db")).unwrap();
        let progress = Lines::default();
        let host = loaded_then_calm_host();
        let result = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: true,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::Captured {
                    host_resource_db_path: Some(owner.path().join("resources.db")),
                    host_cache_dir: Some(owner.path().join("cache")),
                },
                slot_handoff: Some(&handoff),
            },
            |_, _| None,
            |_, _, _, _| None,
        );
        let lines = progress.0.into_inner().unwrap();
        let error = match result {
            Ok(outcomes) => panic!("a checkout of another tree ran: {outcomes:?} {lines:#?}"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.contains("re-acquired verification checkout refused")
                && error.contains("differs from the tree that was admitted"),
            "{error}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("loaded must wait (load)")),
            "host load, not owner locks or resources, released the slot: {lines:#?}"
        );
        assert!(
            handoff.original.borrow().is_none(),
            "the slot was never given back"
        );
        let reacquired = handoff.reacquired.borrow();
        let reacquired = reacquired.as_ref().expect("a slot was taken again");
        assert!(
            !reacquired.path().join("ran").exists(),
            "the gate ran in a checkout it never judged"
        );
    }

    /// A gate whose owner lock is held gives its slot back while it waits,
    /// and runs once the lock is free and it holds a slot again.
    #[test]
    fn a_gate_waiting_for_an_owner_lock_gives_its_slot_back() {
        let recorder = crate::phase_telemetry::Recorder::default();
        let _recording = crate::phase_telemetry::install(recorder.clone());
        const NAMESPACE: &str = "owner-handoff";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let quiet = Lines::default();
        let held = GateOwnerLocks::acquire(
            &running_dir(&root).join("owners"),
            "owned",
            &[],
            "another submit",
            Duration::from_millis(100),
            &quiet,
            (owner.path(), None),
        )
        .unwrap();
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |_, _| false,
        )
        .unwrap();
        let checkout = slot
            .as_mut()
            .unwrap()
            .materialize(&GitRepo::discover(&root).unwrap(), &commit)
            .unwrap();
        let (released, slot_given_back) = std::sync::mpsc::channel();
        let unlock = std::thread::spawn({
            let root = root.clone();
            move || {
                // The lock frees only once the gate's slot is free to take.
                let plan = crate::verification::default_worktree_root_plan(&root);
                let probe = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
                    &root,
                    NAMESPACE,
                    1,
                    &plan,
                    Duration::from_secs(1),
                    &mut |waited, _| waited >= Duration::from_secs(60),
                )
                .unwrap();
                released.send(probe.is_some()).unwrap();
                drop(probe);
                drop(held);
            }
        });
        let gate = synthetic_gate("owned", false, "true");
        let mut store = BrokerStore::open(&owner.path().join("broker.db")).unwrap();
        let progress = Lines::default();
        let host = SequencedAdmissionHost::new(vec![None]);
        let handoff = crate::verification::PooledSlotHandoff::new(
            &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
        );
        let outcomes = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: true,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::Captured {
                    host_resource_db_path: Some(owner.path().join("resources.db")),
                    host_cache_dir: Some(owner.path().join("cache")),
                },
                slot_handoff: Some(&handoff),
            },
            |_, _| None,
            |_, _, _, _| None,
        );
        let counts = handoff.counts();
        unlock.join().unwrap();
        let lines = progress.0.into_inner().unwrap();
        let outcomes = outcomes.unwrap_or_else(|error| panic!("{error}: {lines:#?}"));
        assert!(
            slot_given_back.recv().unwrap(),
            "the gate kept its slot while it waited for an owner lock: {lines:#?}"
        );
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass, "{outcomes:?}");
        assert_eq!(counts, (1, 1), "one release and one re-acquire");
        let (_, phases) = recorder.totals();
        for name in [
            "gate_load_admission",
            "gate_owner_lock_wait",
            "gate_resource_admission",
            "gate_command_setup",
            "gate_command_execution",
        ] {
            assert!(phases.contains_key(name), "missing {name}: {phases:?}");
        }
        assert!(
            lines
                .iter()
                .any(|line| line.contains("owned must wait (owner_locks)")),
            "{lines:#?}"
        );
        assert!(slot.is_some(), "the slot taken again is the caller's");
    }

    /// A gate that holds its cache lease but finds no free slot within the
    /// hold bound hands the lease on (here to a build queued for it) and
    /// queues again, instead of sitting on the cache while the slots stay
    /// busy. It runs once both are free.
    #[test]
    fn a_gate_holding_its_cache_hands_it_on_when_no_slot_frees_in_time() {
        const NAMESPACE: &str = "requeue-merge-sim";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let resource_db = owner.path().join("host-state/resources.db");
        let storage = GateStorageLocations::Captured {
            host_resource_db_path: Some(resource_db.clone()),
            host_cache_dir: Some(owner.path().join("cache")),
        };
        let progress = std::sync::Arc::new(Lines::default());
        let (materialized, cache_owner) = std::sync::mpsc::channel();
        let (build_holds_cache, held) = std::sync::mpsc::channel::<()>();
        let waiter = std::thread::spawn({
            let root = root.clone();
            let commit = commit.clone();
            let database = owner.path().join("waiter.db");
            let storage = storage.clone();
            let progress = progress.clone();
            move || {
                let root_plan = crate::verification::default_worktree_root_plan(&root);
                let mut slot =
                    crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
                        &root,
                        NAMESPACE,
                        1,
                        &root_plan,
                        Duration::from_secs(1),
                        &mut |_, _| false,
                    )
                    .unwrap();
                let checkout = slot
                    .as_mut()
                    .unwrap()
                    .materialize(&GitRepo::discover(&root).unwrap(), &commit)
                    .unwrap();
                materialized
                    .send(git_origin_fingerprint(&checkout))
                    .unwrap();
                held.recv().unwrap();
                let mut gate = synthetic_gate("cached-build", false, "true");
                gate.managed_cache = Some(ManagedGateCache {
                    key: "shared-build".into(),
                    max_bytes: 1024 * 1024,
                });
                gate.resource_wait_seconds = 120;
                let mut store = BrokerStore::open(&database).unwrap();
                let host = SequencedAdmissionHost::new(vec![None]);
                let handoff = crate::verification::PooledSlotHandoff::new(
                    &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
                )
                .with_hold_bound(Duration::from_secs(1))
                // Re-queues until the build has had the cache, however many
                // bounds pass first; the cap has its own test.
                .with_requeue_limit(u32::MAX);
                let outcomes = run_selections_with_admission(
                    &mut store,
                    &root,
                    &checkout,
                    vec![Selection {
                        gate: &gate,
                        triggered_by: None,
                        owner_paths: Vec::new(),
                    }],
                    None,
                    CachePolicy::Bypass,
                    GateRuntimeContext {
                        fresh_checkout: true,
                        progress: &*progress,
                        admission_host: &host,
                        deadline: None,
                        comparison_base: None,
                        storage,
                        slot_handoff: Some(&handoff),
                    },
                    |_, _| None,
                    |_, _, _, _| None,
                );
                (outcomes, handoff.counts())
            }
        });
        let repository = cache_owner.recv_timeout(Duration::from_secs(60)).unwrap();
        let cache_request = |id: &str| crate::HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: id.into(),
            repository: repository.clone(),
            worktree_fingerprint: id.into(),
            run_id: id.into(),
            ttl_seconds: 300,
            holder_pid: Some(std::process::id()),
            resources: vec![crate::HostResourceRequirement {
                key: "managed_cache".into(),
                resource: crate::HostResourceKind::ExclusiveKey {
                    name: managed_cache_lease_name(&repository, "shared-build"),
                },
            }],
        };
        let mut coordinator = crate::HostResourceCoordinator::open(&resource_db).unwrap();
        let build = coordinator.acquire(&cache_request("long-build")).unwrap();
        build_holds_cache.send(()).unwrap();
        let lines = || progress.0.lock().unwrap().clone();
        let started = Instant::now();
        while !lines()
            .iter()
            .any(|line| line.contains("cached-build must wait (resources)"))
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{:#?}",
                lines()
            );
            std::thread::sleep(Duration::from_millis(50));
        }

        // Another submit takes the slot the gate gave back and keeps it.
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let busy = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |waited, _| waited >= Duration::from_secs(20),
        )
        .unwrap()
        .expect("the gate kept its slot while it waited for the cache");
        // The build finishes; the gate takes the cache and waits for a slot.
        coordinator
            .release(
                &build.lease.lease_id,
                build.lease.generation,
                &build.ownership_token,
            )
            .unwrap();
        // The gate takes the cache, finds the slot still busy at its bound,
        // and gives the cache back.
        let started = Instant::now();
        while !lines()
            .iter()
            .any(|line| line.contains("found no free verification slot within"))
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{:#?}",
                lines()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        // A second build queues for the cache; it gets it while the gate
        // still waits, because the gate hands the cache on at each bound.
        let second = coordinator
            .acquire_with_wait(
                &cache_request("second-build"),
                Duration::from_secs(60),
                |_| {},
            )
            .unwrap_or_else(|error| panic!("{error}: {:#?}", lines()));
        assert!(
            !waiter.is_finished(),
            "the gate finished while the slot was busy: {:#?}",
            lines()
        );
        coordinator
            .release(
                &second.lease.lease_id,
                second.lease.generation,
                &second.ownership_token,
            )
            .unwrap();
        drop(busy);
        let (outcomes, counts) = waiter.join().unwrap();
        let outcomes = outcomes.unwrap_or_else(|error| panic!("{error}: {:#?}", lines()));
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass, "{outcomes:?}");
        assert_eq!(counts, (1, 1), "one release and one successful re-acquire");
    }

    /// A gate re-queues for its resources at most its limit of times; past
    /// it, the gate is deferred before it starts (retryable, no verdict) and
    /// its cache lease is free for others, instead of cycling between the
    /// resource queue and a busy slot pool for ever.
    #[test]
    fn a_gate_that_keeps_finding_no_slot_is_deferred_after_its_requeues() {
        const NAMESPACE: &str = "requeue-cap";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let resource_db = owner.path().join("host-state/resources.db");
        let storage = GateStorageLocations::Captured {
            host_resource_db_path: Some(resource_db.clone()),
            host_cache_dir: Some(owner.path().join("cache")),
        };
        let progress = std::sync::Arc::new(Lines::default());
        let (materialized, cache_owner) = std::sync::mpsc::channel();
        let (build_holds_cache, held) = std::sync::mpsc::channel::<()>();
        let waiter = std::thread::spawn({
            let root = root.clone();
            let commit = commit.clone();
            let database = owner.path().join("waiter.db");
            let storage = storage.clone();
            let progress = progress.clone();
            move || {
                let root_plan = crate::verification::default_worktree_root_plan(&root);
                let mut slot =
                    crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
                        &root,
                        NAMESPACE,
                        1,
                        &root_plan,
                        Duration::from_secs(1),
                        &mut |_, _| false,
                    )
                    .unwrap();
                let checkout = slot
                    .as_mut()
                    .unwrap()
                    .materialize(&GitRepo::discover(&root).unwrap(), &commit)
                    .unwrap();
                materialized
                    .send(git_origin_fingerprint(&checkout))
                    .unwrap();
                held.recv().unwrap();
                let mut gate = synthetic_gate("cached-build", false, "touch ran");
                gate.managed_cache = Some(ManagedGateCache {
                    key: "shared-build".into(),
                    max_bytes: 1024 * 1024,
                });
                gate.resource_wait_seconds = 120;
                let mut store = BrokerStore::open(&database).unwrap();
                let host = SequencedAdmissionHost::new(vec![None]);
                let handoff = crate::verification::PooledSlotHandoff::new(
                    &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
                )
                .with_hold_bound(Duration::from_millis(500))
                .with_requeue_limit(1);
                let outcomes = run_selections_with_admission(
                    &mut store,
                    &root,
                    &checkout,
                    vec![Selection {
                        gate: &gate,
                        triggered_by: None,
                        owner_paths: Vec::new(),
                    }],
                    None,
                    CachePolicy::Bypass,
                    GateRuntimeContext {
                        fresh_checkout: true,
                        progress: &*progress,
                        admission_host: &host,
                        deadline: None,
                        comparison_base: None,
                        storage,
                        slot_handoff: Some(&handoff),
                    },
                    |_, _| None,
                    |_, _, _, _| None,
                );
                (outcomes, handoff.counts(), slot.is_some())
            }
        });
        let repository = cache_owner.recv_timeout(Duration::from_secs(60)).unwrap();
        let cache_request = |id: &str| crate::HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: id.into(),
            repository: repository.clone(),
            worktree_fingerprint: id.into(),
            run_id: id.into(),
            ttl_seconds: 300,
            holder_pid: Some(std::process::id()),
            resources: vec![crate::HostResourceRequirement {
                key: "managed_cache".into(),
                resource: crate::HostResourceKind::ExclusiveKey {
                    name: managed_cache_lease_name(&repository, "shared-build"),
                },
            }],
        };
        let mut coordinator = crate::HostResourceCoordinator::open(&resource_db).unwrap();
        let build = coordinator.acquire(&cache_request("long-build")).unwrap();
        build_holds_cache.send(()).unwrap();
        let lines = || progress.0.lock().unwrap().clone();
        let started = Instant::now();
        while !lines()
            .iter()
            .any(|line| line.contains("cached-build must wait (resources)"))
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{:#?}",
                lines()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        // Another submit takes the given-back slot and keeps it throughout.
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let busy = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |waited, _| waited >= Duration::from_secs(20),
        )
        .unwrap()
        .expect("the gate kept its slot while it waited for the cache");
        coordinator
            .release(
                &build.lease.lease_id,
                build.lease.generation,
                &build.ownership_token,
            )
            .unwrap();
        let (outcomes, counts, held_a_slot) = waiter.join().unwrap();
        let outcomes = outcomes.unwrap_or_else(|error| panic!("{error}: {:#?}", lines()));
        assert_eq!(outcomes.len(), 1, "{outcomes:?}");
        assert_eq!(outcomes[0].status, GateStatus::Error, "{outcomes:?}");
        assert_eq!(counts, (1, 0), "released once, never taken again");
        assert!(!held_a_slot);
        let lines = lines();
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("found no free verification slot within"))
                .count(),
            1,
            "one re-queue, then deferred: {lines:#?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("could not start")
                && line.contains("no verification slot freed while the gate held")),
            "{lines:#?}"
        );
        assert!(!busy.path().join("ran").exists());
        // The deferred gate left the cache free.
        let after = coordinator.acquire(&cache_request("after")).unwrap();
        coordinator
            .release(
                &after.lease.lease_id,
                after.lease.generation,
                &after.ownership_token,
            )
            .unwrap();
        drop(busy);
    }

    /// An in-slot attempt that fails in a way the established path would
    /// retry or wait on (here the owner-lock directory cannot be created)
    /// gives the slot back before that path runs.
    #[test]
    fn a_failed_admission_probe_gives_the_slot_back() {
        const NAMESPACE: &str = "probe-error";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let run_dir = running_dir(&root);
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::write(run_dir.join("owners"), "not a directory\n").unwrap();
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |_, _| false,
        )
        .unwrap();
        let checkout = slot
            .as_mut()
            .unwrap()
            .materialize(&GitRepo::discover(&root).unwrap(), &commit)
            .unwrap();
        let gate = synthetic_gate("owned", false, "true");
        let mut store = BrokerStore::open(&owner.path().join("broker.db")).unwrap();
        let progress = Lines::default();
        let host = SequencedAdmissionHost::new(vec![None]);
        let handoff = crate::verification::PooledSlotHandoff::new(
            &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
        );
        let result = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: true,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::Captured {
                    host_resource_db_path: Some(owner.path().join("resources.db")),
                    host_cache_dir: Some(owner.path().join("cache")),
                },
                slot_handoff: Some(&handoff),
            },
            |_, _| None,
            |_, _, _, _| None,
        );
        let counts = handoff.counts();
        let lines = progress.0.into_inner().unwrap();
        assert!(
            result.is_err(),
            "an unusable owner-lock directory was not reported"
        );
        assert_eq!(counts, (1, 0), "{lines:#?}");
        assert!(
            lines
                .iter()
                .any(|line| line.contains("owned must wait (probe_error)")),
            "{lines:#?}"
        );
        assert!(slot.is_none(), "the slot was kept through a failed probe");
    }
}
