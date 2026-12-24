//! Durable coordination for Git and GitHub CLI operations.
//!
//! The broker does not reimplement either CLI. It fixes the executable,
//! classifies the requested argv, journals a redacted intent, serializes
//! repository writes with `flock`, and records the outcome. A process death
//! after the command starts becomes `outcome_unknown`; later writes fail
//! closed until an operator reconciles that journal row. Once the child has
//! exited, its known outcome is written to an on-disk outcome journal before
//! the database is asked, so a busy database delays the record instead of
//! losing it (see the `outcome_journal` module).

use crate::broker::{Broker, BrokerOpError};
use crate::types::{
    CoordinatedOperation, NewCoordinatedOperation, OperationEffect, OperationIdentityProvenance,
    OperationProvider, OperationStatus,
};
pub(crate) use git_scopes::{canonical_fetch_args, strict_push_args};
pub use outcome_journal::{OutcomeConflict, PendingOutcomeRecord};
pub(crate) use push_and_coordinated::{
    github_command, is_within, operation_owner_proven_gone, running_operation_orphaned,
    worktree_relative_push_sources,
};
use push_and_coordinated::{is_github_pull_request_merge, provider_command};
use serde_json::json;
use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod branches;
mod capture_state;
mod classify_gh;
mod classify_git;
mod config_refusals;
mod coordination_keys;
mod deadline;
mod deadline_check;
mod deadline_reads;
mod durations;
mod effects;
mod fetch_settlement;
mod flags;
mod git_arguments;
mod git_scopes;
mod heartbeat;
mod heartbeat_state;
mod holder_info;
mod holder_record;
mod holder_recording;
mod journal_details;
mod lane_decision;
mod lane_reasons;
mod lane_refusal;
mod lane_timing;
mod lanes;
mod liveness_view;
mod local_locks;
mod lock_files;
mod merge_ref;
mod missing_flags;
mod observed_output;
mod origin;
pub(crate) mod outcome_journal;
mod processes;
mod progress;
#[cfg(test)]
mod provider_span_tests;
mod push_and_coordinated;
mod push_shape;
mod push_targets;
mod push_types;
mod read_budgets;
mod readers;
mod reconciliation_types;
mod redaction;
mod ref_targets;
mod report_types;
mod repository_keys;
mod rewritten;
mod scope_keys;
mod scopes;
mod unknown_outcome;
mod unknown_outcome_display;
mod validation;
mod wait_details;
mod write_lock;
mod write_lock_holder;
mod write_lock_shared;
mod write_lock_wait;

use branches::git_destructive_branch_targets;
use branches::push_branch_name;
use capture_state::MAX_COORDINATED_OUTPUT_BYTES;
use capture_state::OutputCaptureState;
pub use classify_gh::classify_gh;
pub use classify_git::classify_git;
pub(crate) use config_refusals::normalize_repeated_program_name;
pub(crate) use config_refusals::refuse_code_executing_git_options;
#[cfg(test)]
use config_refusals::refuse_code_executing_git_options_with_env;
pub(crate) use coordination_keys::has_unresolved_repository_wide_mutation;
pub(crate) use coordination_keys::local_repository_has_coordination_key;
pub(crate) use coordination_keys::pending_repository_wide_writes;
pub(crate) use coordination_keys::repository_wide_write_since;
use deadline::AdmissionDeadline;
pub(crate) use durations::humanize_duration;
pub(crate) use durations::humanize_ms;
use durations::unix_now_ms;
use effects::has_any;
use effects::resolve_effect;
use flags::has_forced_refspec;
use flags::has_short_flag;
use git_arguments::git_explicit_directory;
use git_arguments::git_subcommand_args;
use git_arguments::git_subcommand_index;
use heartbeat::OperationHeartbeat;
use heartbeat::OperationHeartbeatState;
use holder_info::LockHolderInfo;
#[cfg(test)]
use holder_info::lock_holder_info;
use holder_info::lock_holder_info_for_domain;
use holder_info::lock_holder_info_for_scope;
pub(crate) use holder_record::LockHolderRecord;
use holder_record::lock_holder_record_path;
#[cfg(test)]
pub(crate) use holder_recording::recorded_lock_holder;
use holder_recording::with_recorded_holder;
use holder_recording::write_lock_holder_record;
use journal_details::journal_details;
pub(crate) use journal_details::refuse_session_repository_mismatch;
use lane_decision::LaneTelemetry;
use lane_decision::NarrowLaneDecision;
use lane_reasons::session_lane_reason;
use lane_reasons::wide_push_lane_reason;
use lane_refusal::lane_refusal_details;
use lane_timing::add_coordination_timing;
use lane_timing::coordination_timing_value;
use lanes::narrow_lane_kind;
pub(crate) use lanes::session_branch_push_lane;
use lanes::session_hooks_hold_repository_lock_enabled;
pub use liveness_view::OperationLivenessView;
pub(crate) use liveness_view::emit_operation_progress;
pub(crate) use liveness_view::operation_liveness_summary;
pub(crate) use liveness_view::operation_liveness_view;
pub(crate) use liveness_view::operation_liveness_view_summary;
pub(crate) use local_locks::try_acquire_local_repository_read_lanes;
#[cfg(test)]
pub(crate) use local_locks::try_acquire_local_repository_write_lock;
pub(crate) use local_locks::try_acquire_local_repository_write_lock_as;
use lock_files::open_repository_write_lock_file;
use lock_files::repository_write_lock_path;
use lock_files::wide_intent_key;
use merge_ref::RefDeterminationMeasurement;
use merge_ref::measure_pr_merge_ref_determination;
pub(crate) use missing_flags::DESTRUCTIVE_FLAG_REQUIRED;
pub(crate) use missing_flags::GH_REPO_REQUIRED;
pub(crate) use missing_flags::MissingOperationFlags;
pub(crate) use missing_flags::REMOTE_GIT_REPO_REQUIRED;
pub(crate) use missing_flags::missing_operation_flags;
pub(crate) use observed_output::CapturedOutput;
use observed_output::ProviderObservation;
use observed_output::output_within;
use observed_output::output_within_capture_limit;
use observed_output::output_within_observed;
pub(crate) use origin::PullRequestRefs;
use origin::gh_pr_refs;
use origin::git_positionals;
use origin::verify_github_origin;
use processes::hooks_outside_lock_setting;
use processes::pre_push_hook_budget;
pub(crate) use processes::process_is_gone;
use progress::append_progress_event;
use progress::consume_progress_file;
pub(crate) use push_shape::PushKind;
#[cfg(test)]
pub(crate) use push_shape::PushShape;
pub(crate) use push_shape::classify_push;
use push_shape::export_push_shape;
use push_shape::is_push;
use push_targets::GitPushBranchTargets;
use push_targets::git_push_branch_targets;
use push_types::ExactPushDestination;
use push_types::ExactPushPlan;
pub use push_types::PostMergeCleanupReport;
pub use push_types::PostMergeCleanupState;
use push_types::PushPlanning;
pub use push_types::PushedRef;
pub(crate) use read_budgets::is_long_running_read;
use read_budgets::read_operation_budget;
#[cfg(test)]
use read_budgets::read_operation_budget_from;
use readers::discard_output_capture;
use readers::finish_output_capture;
use readers::join_output_reader;
use readers::spawn_output_reader;
pub use reconciliation_types::OperationReconcileReport;
pub use reconciliation_types::OperationReconciliation;
pub use reconciliation_types::OperationReconciliationRecovery;
pub use reconciliation_types::OperationReconciliationState;
pub use reconciliation_types::OperationShowReport;
use ref_targets::GhRefTargets;
use ref_targets::destructive_branch_targets;
pub use report_types::CoordinatedCommand;
pub use report_types::CoordinatedOperationReport;
pub(crate) use report_types::RemoteDefaultObservation;
use repository_keys::GitOperationKind;
use repository_keys::canonical_local_repository;
use repository_keys::git_operation_kind;
use repository_keys::local_repository_coordination_key;
use rewritten::git_rewritten_branches;
use rewritten::same_directory;
use scope_keys::coordination_lock_key;
use scope_keys::session_commit_scope;
use scope_keys::stored_resource_scope;
use scopes::first_positional;
use scopes::resource_lock_scope;
pub use unknown_outcome::UnknownOutcomeRecovery;
use validation::stable_hash;
use validation::validate_authorization_reason;
use validation::validate_repository;
use validation::validate_scope;
use wait_details::coordination_wait_details;
use wait_details::unidentified_lock_holder;
pub(crate) use write_lock::RepositoryWriteLock;

/// How long an invocation is willing to queue for the repository write lock.
/// This is a property of the caller's patience, not of the command, so it is
/// passed per invocation rather than carried on the request (issue #138).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QueueWait {
    /// Queue until the lock is free.
    #[default]
    Forever,
    /// Refuse immediately if the lock is held, so the caller can report honestly
    /// instead of parking.
    Refuse,
    /// Queue, but give up after this many seconds.
    Seconds(u64),
}

/// How long `--no-wait` admission may spend preparing before it gives up.
///
/// `--no-wait` says "refuse rather than queue", not "do no work": remote
/// resolution and a pre-push dry run still have to run, and against a healthy
/// remote they take seconds. A budget keeps "promptly" meaningful without
/// turning a slow network into a refusal on every call.
const NO_WAIT_ADMISSION_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// Default budgets for read-only coordinated operations whose caller set none.
///
/// A read takes no lock and no write block applies to it, so the only thing an
/// unbounded read can wait on is the provider. The 30 s GitHub bound leaves
/// callers with a 45 s deadline time to report the broker diagnostic instead
/// of killing it. Keep Git's 90 s allowance for slower local repository reads.
/// `--queue-timeout` still sets the bound explicitly, and
/// `AETHYME_BROKER_READ_BUDGET_SECS` overrides either default (#555, #706).
pub(crate) const GITHUB_READ_OPERATION_BUDGET: std::time::Duration =
    std::time::Duration::from_secs(30);

pub(crate) const GIT_READ_OPERATION_BUDGET: std::time::Duration =
    std::time::Duration::from_secs(90);

/// How often a bounded child is checked for completion.
const ADMISSION_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// Environment contract for wrapped commands that can report meaningful
/// progress. Each complete line is either a human-readable message or a JSON
/// object containing `message` and optional `phase` fields.
pub(crate) const BROKER_OPERATION_PROGRESS_ENV: &str = "AETHYME_BROKER_PROGRESS_FILE";

/// Liveness payload shape this build understands. A payload claiming a newer
/// version is reported as unknown rather than interpreted with these keys.
const OPERATION_LIVENESS_SCHEMA_VERSION: i64 = 1;

const OPERATION_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);

const OPERATION_STALL_AFTER: Duration = Duration::from_secs(60);

const OPERATION_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(100);

const OPERATION_LOCK_PROGRESS_INTERVAL: Duration = Duration::from_secs(2);

/// The budget of the pre-push hook run before the lock, separate from the
/// queue and transfer deadline. A hook that runs outside every lock blocks no
/// other session, so it gets a generous bound of its own instead of the push's
/// 60 s queue budget; the transfer still gets that whole budget afterwards.
/// `[coordination] pre_push_hook_budget_seconds` overrides it.
const PRE_PUSH_HOOK_BUDGET: Duration = Duration::from_secs(20 * 60);

#[cfg(test)]
mod git_storage_maintenance_tests {
    use super::*;

    #[test]
    fn native_dependency_scope_is_issue_only_and_serialized() {
        let args = |items: &[&str]| {
            items
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>()
        };
        let add = args(&[
            "api",
            "-X",
            "POST",
            "repos/o/n/issues/12/dependencies/blocked_by",
            "-F",
            "issue_id=345",
        ]);
        let remove = args(&[
            "api",
            "-X",
            "DELETE",
            "repos/o/n/issues/12/dependencies/blocked_by/345",
        ]);
        assert_eq!(
            resource_lock_scope(OperationProvider::Github, &add).as_deref(),
            Some("issues/dependencies")
        );
        assert_eq!(
            resource_lock_scope(OperationProvider::Github, &remove).as_deref(),
            Some("issues/dependencies")
        );
        let invalid = args(&["api", "-X", "DELETE", "repos/o/n/git/refs/heads/main"]);
        assert_ne!(
            resource_lock_scope(OperationProvider::Github, &invalid).as_deref(),
            Some("issues/dependencies")
        );
    }

    fn classify(args: &[&str]) -> Option<OperationEffect> {
        classify_git(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn loose_object_maintenance_preserves_unreachable_objects_and_pending_work() {
        let temporary = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let mut command = std::process::Command::new("git");
            for (key, _) in std::env::vars_os() {
                if key.to_string_lossy().starts_with("GIT_") {
                    command.env_remove(key);
                }
            }
            let output = command
                .current_dir(temporary.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "Fixture"]);
        run(&["config", "user.email", "fixture@example.invalid"]);
        std::fs::write(temporary.path().join("tracked"), b"committed").unwrap();
        run(&["add", "tracked"]);
        run(&["commit", "-qm", "base"]);
        let head = run(&["rev-parse", "HEAD"]);
        std::fs::write(temporary.path().join("pending"), b"uncommitted").unwrap();
        let object = run(&["hash-object", "-w", "pending"]);
        let status = run(&["status", "--porcelain=v1"]);
        let index = std::fs::read(temporary.path().join(".git/index")).ok();
        let resolution = temporary.path().join(".git/rr-cache/fixture/postimage");
        std::fs::create_dir_all(resolution.parent().unwrap()).unwrap();
        std::fs::write(&resolution, b"saved resolution").unwrap();
        let pack_count = || {
            std::fs::read_dir(temporary.path().join(".git/objects/pack"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.extension()
                        .is_some_and(|extension| extension == "pack")
                })
                .count()
        };
        let packs_before = pack_count();
        run(&[
            "-c",
            "pack.threads=1",
            "maintenance",
            "run",
            "--no-quiet",
            "--task=loose-objects",
        ]);
        assert!(
            pack_count() > packs_before,
            "maintenance must perform real packing, not silently skip"
        );
        assert_eq!(run(&["rev-parse", "HEAD"]), head);
        assert_eq!(run(&["cat-file", "blob", object.trim()]), "uncommitted");
        assert_eq!(run(&["status", "--porcelain=v1"]), status);
        assert_eq!(
            std::fs::read(temporary.path().join(".git/index")).ok(),
            index
        );
        assert_eq!(std::fs::read(resolution).unwrap(), b"saved resolution");
    }

    #[test]
    fn maintenance_admission_refuses_ambient_routing_without_changing_process_environment() {
        let args = ["maintenance", "run", "--task=loose-objects"].map(str::to_owned);
        for name in git_scopes::GIT_REPOSITORY_ROUTING_ENV_NAMES {
            assert!(refuse_code_executing_git_options_with_env(&args, |key| key == *name).is_err());
        }
        assert!(refuse_code_executing_git_options_with_env(&args, |_| false).is_ok());
        for name in ["GIT_SSH_COMMAND", "GIT_SSH", "GIT_PROXY_COMMAND"] {
            assert!(refuse_code_executing_git_options_with_env(&args, |key| key == name).is_ok());
        }
    }

    #[test]
    fn maintenance_admission_stays_bound_to_its_repository() {
        for option in ["--git-dir", "--work-tree", "--namespace", "--super-prefix"] {
            for mut prefix in [
                vec![format!("{option}=/other")],
                vec![option.into(), "/other".into()],
            ] {
                prefix.extend(["maintenance", "run", "--task=loose-objects"].map(str::to_owned));
                assert!(
                    refuse_code_executing_git_options(&prefix).is_err(),
                    "{prefix:?}"
                );
            }
        }
        let args = [
            "-c",
            "pack.threads=1",
            "maintenance",
            "run",
            "--task=loose-objects",
        ]
        .map(str::to_owned);
        assert!(refuse_code_executing_git_options(&args).is_ok());
        assert_eq!(classify_git(&args), Some(OperationEffect::Write));
    }

    #[test]
    fn only_closed_non_pruning_maintenance_uses_write_authority() {
        assert_eq!(
            classify(&["maintenance", "run", "--task=loose-objects"]),
            Some(OperationEffect::Write)
        );
        assert_eq!(
            classify(&["maintenance", "run", "--no-quiet", "--task=loose-objects"]),
            Some(OperationEffect::Write)
        );
        for args in [
            vec!["maintenance", "run"],
            vec!["maintenance", "run", "--task=gc"],
            vec!["maintenance", "run", "--task=loose-objects", "--task=gc"],
            vec!["maintenance", "start"],
            vec!["gc"],
            vec!["gc", "--auto"],
            vec!["gc", "--prune=now"],
            vec!["prune", "--expire=now"],
            vec!["prune-packed"],
            vec!["repack", "-ad"],
            vec!["rerere", "gc"],
        ] {
            assert_eq!(
                classify(&args),
                Some(OperationEffect::Destructive),
                "{args:?}"
            );
        }
        let args = ["maintenance", "run", "--task=loose-objects"].map(str::to_owned);
        assert_eq!(
            git_scopes::resource_scope(&args),
            None,
            "maintenance must retain the repository-wide lock"
        );
    }
}
