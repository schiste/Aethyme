//! Tests of broker garbage collection, one file per topic.
//!
//! Fixtures more than one topic uses are imported here, so a topic file needs
//! only `use super::*`.

use super::*;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use closed_checkout_fixture::{
    closed_artifact_cache, closed_artifact_sweep_fixture, enable_closed_artifact_sweep,
    enable_ignored_directory_sweep, managed_test_artifact_producer, run_closed_artifact_sweep,
    set_closed_worktree_grace, unknown_ignored_directory,
};
use removal_hook::{
    ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT, ArtifactSweepTestMutation,
    ArtifactSweepTestMutationInterrupt,
};
pub(super) use removal_hook::{
    ARTIFACT_WORKER_ADMISSION_ATTEMPTS, HOST_DELETER_DIRECTORY, before_gc_artifact_removal_mutation,
};
#[cfg(unix)]
use support::age_open_session_for_retirement;
use support::{
    commit_fixture, dir, git, pacing_fixture_broker, repository_with_pending_gc_journal,
    test_worker_retry_pending,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use support::{registered_orphan_fixture, set_cohort_resolution_error};

mod abandoned_sessions;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod apply_refusals;
mod autonomous_sweep;
mod broker_open;
mod cache_discovery;
mod cache_laps;
mod capacity_slices;
mod checkout_requests;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod closed_checkout_fixture;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod closed_checkouts;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod closed_session_move;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod cohort_index;
mod compact_lane;
mod detached_worker;
mod gc_lock;
mod host_worker;
mod ignored_directories;
mod interrupted_paths;
mod journal_abandon;
mod journal_schemas;
mod metrics_rows;
mod orphan_roots;
mod pass_admission;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod plan_blockers;
mod plan_bounds;
mod post_boot_hold;
mod recovery_archives;
mod removal_hook;
mod retained_outbox;
mod session_pages;
mod stored_state;
mod support;
mod sweep_budget;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod sweep_deadline_refusals;
mod tree_unlinks;
mod worker_loop;
