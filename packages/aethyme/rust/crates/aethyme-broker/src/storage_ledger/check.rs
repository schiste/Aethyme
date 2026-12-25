//! The start-of-command check, the detached worker and its lock.
//!
//! Every broker command calls [`command_start`]: one `statvfs` per root and a
//! read of two small files (the summary and the worker lock), never a walk
//! and never `ps`. Over a budget or below a floor it starts the worker
//! detached, at most once a minute and never while a worker is alive. Only
//! commands on an explicit list of writers (`start`, a bare `submit`, a bare
//! `submit prepare`) may refuse, only for the volumes they write to, and
//! only below the hard minimum after a bounded reclaim (time and bytes)
//! failed; between the minimum and the floor they proceed and advice warns.
//!
//! The worker holds `<host state>/storage-worker.lock`, a record of its pid,
//! start time and heartbeat. Every walk and deletion refreshes the
//! heartbeat at least every second, so a lock is taken over only when its
//! owner is gone (pid not running, or running with another start time) or
//! its heartbeat stopped for [`STALE_HEARTBEAT`], far longer than any step
//! between two refreshes; the old owner checks its token at every refresh
//! and stops once it lost the lock, so two workers never walk at once.

use super::evict::{self, Candidate, Reason, duration_ms};
use super::{
    Budgets, Class, Ledger, PassReport, Root, RootKind, STORAGE_ROOT_MARKER, SUMMARY_FILE, Volume,
    now_ms, write_atomically,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod archive_floor_removal;
mod command_hook;
mod human_size;
mod pass_support;
mod registration;
mod registry;
mod run_pass;
mod staged_deletion;
mod start_verdict;
mod summary;
mod volume_space;
mod worker_checks;
mod worker_lock;
mod worker_lock_release;
mod worker_pass;
mod worker_spawn;

pub(super) use archive_floor_removal::{ARCHIVE_FLOOR_BUDGET, archive_floor_pass};
use archive_floor_removal::{elapsed, kept_at_removal};
pub use command_hook::{ENABLE_ENV, command_start, enabled, update_payload};
pub use human_size::human;
pub use pass_support::PassInputs;
pub(crate) use pass_support::forget;
pub(super) use pass_support::is_node_compile_cache_day;
use pass_support::landing_delta;
pub use registration::{adopt, register_gate_budget, register_root};
pub(crate) use registry::registered_repositories;
use registry::{Registered, registered};
pub use registry::{adopted_storage_roots, roots};
pub use run_pass::run_pass;
pub use staged_deletion::{
    STAGED_BYTES_SUFFIX, STAGED_DELETION_PREFIX, STAGED_DELETION_WAIT, StagedDeletion,
    request_staged_deletion, staged_deletions,
};
use start_verdict::worker_alive;
pub use start_verdict::{Decision, decide, writes_to};
pub use summary::{ExpiringArchive, Reclaimable, Summary};
pub use volume_space::statvfs;
pub use worker_checks::{
    ephemeral_executable, install_locations, start_check_allowed, worker_executable,
};
pub use worker_lock::{LockRecord, Owner, WorkerLock, owner_state};
pub use worker_pass::run_worker_pass;
pub use worker_spawn::{lower_priority, spawn_worker};

pub const LOCK_FILE: &str = "storage-worker.lock";

/// Roots registered by repositories and adoptions (`<host state>/storage-roots.json`).
pub const ROOTS_FILE: &str = "storage-roots.json";

/// Repositories' configured gate cache budgets
/// (`<host state>/storage-gate-budgets.json`).
pub const GATE_BUDGETS_FILE: &str = "storage-gate-budgets.json";

pub const STALE_HEARTBEAT: Duration = Duration::from_secs(15 * 60);

const KICK_EVERY: Duration = Duration::from_secs(60);

const REFRESH_EVERY: Duration = Duration::from_secs(10 * 60);

const MEASURE_BUDGET: Duration = Duration::from_secs(60);

const PACE: Duration = Duration::from_millis(200);

/// Reclaim at command start stops after this long.
pub const RECLAIM_TIME: Duration = Duration::from_millis(500);

#[cfg(not(unix))]
fn total_bytes(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
thread_local! {
    /// Test hook: runs on an archive's path once every check before its
    /// removal passed, just before the last keep marker read.
    pub(super) static BEFORE_ARCHIVE_REMOVAL_FOR_TEST: std::cell::RefCell<Option<RemovalHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) type RemovalHook = Box<dyn Fn(&Path)>;
