//! Checkout snapshots: the one safety net before a checkout is removed.
//!
//! A snapshot is one ref, `refs/aethyme/snapshots/<session-id>`, pointing at
//! an envelope commit **E**. Everything a checkout holds that Git does not
//! already name is reachable from E, in the shape `git stash apply --index`
//! accepts:
//!
//! * **H**, the checkout's HEAD (a detached HEAD works the same way; an
//!   unborn HEAD gets an empty-tree root commit).
//! * **I**, the index: a commit of `write-tree` over a copy of the real
//!   index, parent H. With unmerged entries I carries H's tree and the raw
//!   index is stored in the envelope's `git-state/` instead.
//! * **U**, the untracked, non-ignored files: a parentless commit built in an
//!   empty private index. Skipped when there are none. Ignored files are
//!   never listed or read.
//! * **W**, the stash-shaped working-tree commit: the tracked working state,
//!   parents `[H, I, U?]`.
//! * **E**, the envelope: parents `[W, pins...]` (the commits only this
//!   checkout names, chained in octopus commits of at most 64 parents), tree
//!   `git-state/` (operation markers, rebase todo, the raw index when
//!   unmerged, `logs/HEAD`), and a message recording `working_tree_hash`,
//!   branch, close reason, creation time and the detached/unborn flags.
//!
//! Every Git child, `commit-tree` included, runs through the deadline-aware
//! runners of `crate::git`; private indexes live under
//! `<common>/aethyme-broker/indexes` and are removed on every path.
//!
//! Taking a snapshot only writes objects and one ref; it deletes nothing, and
//! a failure never blocks the caller ([`Broker::snapshot_before_removal_within`]).

use crate::git::{GitError, GitRepo, SnapshotGitCall, run_snapshot_git};
use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

mod backfill;
mod broker_snapshots;
mod error_causes;
mod existing;
mod failure_samples;
mod git_call;
mod git_objects;
mod git_probe;
mod index_stat;
mod parsing;
mod pins;
mod restore;
mod restore_errors;
mod stage_listing;
mod state_files;
mod submodules;
mod take;
#[cfg(test)]
mod tests;
mod working_state;
mod working_trees;

pub(crate) use backfill::lap_budget;
use error_causes::denied_by_environment;
use existing::describe_existing;
pub(super) use existing::holds_more_than_head;
pub(super) use existing::snapshot_head_of;
pub(crate) use existing::snapshot_ref;
use git_call::Ctx;
use git_call::IDENTITY;
use index_stat::add_pathspecs;
use index_stat::copy_index_for_refresh;
#[cfg(test)]
use index_stat::stamp_racy;
use parsing::is_object_id;
use parsing::message_field;
pub(in crate::broker) use parsing::path_from_bytes;
use pins::collect_pins;
use pins::flagged_index_entries;
use pins::pin_parents;
pub(crate) use restore::restore_from_snapshot;
use state_files::collect_state_files;
use state_files::state_tree;
use submodules::unsaved_submodules;
pub(crate) use take::snapshot_checkout_at;
pub(super) use working_state::checkout_matches_snapshot;
use working_state::working_state_index;
pub(super) use working_state::working_tree_hash_of;
use working_trees::WorkingState;
use working_trees::working_state_trees;

/// The markers whose presence says a merge, rebase, cherry-pick, revert or
/// bisect is in progress.
const OPERATION_MARKERS: [&str; 7] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
];

/// Namespace of the snapshot refs.
pub(crate) const SNAPSHOT_REF_PREFIX: &str = "refs/aethyme/snapshots/";

/// Untracked content above this is refused (`snapshot_too_large`).
const UNTRACKED_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Parents of one commit in the pin chain, at most.
const PINS_PER_COMMIT: usize = 64;

/// One operation-state file larger than this is not stored.
const STATE_FILE_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Operation-state files stored, at most.
const STATE_FILES_MAX: usize = 400;

/// Directory depth read inside an operation-state directory.
const STATE_DEPTH_MAX: usize = 4;

/// Largest paths named by a `snapshot_too_large` refusal.
const LARGEST_PATHS_NAMED: usize = 5;

/// Time a snapshot taken on the agent-facing `finish` path may take.
pub(crate) const FINISH_SNAPSHOT_BUDGET: Duration = Duration::from_secs(10);

/// Paths named in a refusal, at most.
const PATHS_NAMED: usize = 20;

/// Time one inline snapshot may take.
pub(crate) const SNAPSHOT_BUDGET: Duration = Duration::from_secs(120);

/// Files of an operation state kept besides [`OPERATION_MARKERS`].
const EXTRA_STATE_FILES: [&str; 3] = ["MERGE_MSG", "MERGE_MODE", "ORIG_HEAD"];

/// Files that name the commits an operation is working on.
const PIN_FILES: [&str; 8] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge/onto",
    "rebase-merge/orig-head",
    "rebase-apply/onto",
    "rebase-apply/orig-head",
    "sequencer/head",
];

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// A snapshot that exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    /// The envelope commit the ref points at.
    pub(crate) envelope: String,
    /// The stash-shaped commit `restore_from_snapshot` applies.
    pub(crate) worktree_commit: String,
    pub(crate) head: String,
    pub(crate) working_tree_hash: String,
    /// The existing snapshot already described this state.
    pub(crate) reused: bool,
    pub(crate) pins: usize,
    pub(crate) detached: bool,
    pub(crate) unborn: bool,
    pub(crate) unmerged: bool,
}

/// Why no snapshot was taken. Nothing was written.
#[derive(Debug)]
pub(crate) enum SnapshotError {
    /// A dirty submodule, or one whose HEAD is not on its remote.
    SubmoduleUnsaved {
        paths: Vec<String>,
    },
    /// An untracked directory holds its own Git repository: its files and
    /// commits would not be captured (a gitlink only names a commit).
    NestedRepository {
        paths: Vec<String>,
    },
    /// An index entry is assume-unchanged or skip-worktree: `add -u` skips
    /// it, so edits to it would be dropped silently.
    IndexFlags {
        paths: Vec<String>,
    },
    /// Untracked content above [`UNTRACKED_MAX_BYTES`]; the largest paths,
    /// never their contents.
    TooLarge {
        bytes: u64,
        largest: Vec<(String, u64)>,
    },
    Deadline,
    Git(String),
    Io(String),
    /// The write was refused by the environment (EPERM or EACCES, as a
    /// sandbox inherited from the agent that spawned the worker answers):
    /// nothing is wrong with the checkout, and a process in another context
    /// can take the snapshot. Still no snapshot, so still no removal.
    EnvironmentDenied(String),
    /// This process is sandboxed ([`crate::sandbox_context`]): no attempt
    /// was made.
    Sandboxed,
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SubmoduleUnsaved { paths } => write!(
                formatter,
                "snapshot_submodule_unsaved: {} not saved ({})",
                if paths.len() == 1 {
                    "a submodule is"
                } else {
                    "submodules are"
                },
                paths.join(", ")
            ),
            Self::NestedRepository { paths } => write!(
                formatter,
                "snapshot_nested_repository: untracked nested Git repositories are not captured ({})",
                paths.join(", ")
            ),
            Self::IndexFlags { paths } => write!(
                formatter,
                "snapshot_index_flags: assume-unchanged or skip-worktree entries ({})",
                paths.join(", ")
            ),
            Self::TooLarge { bytes, largest } => write!(
                formatter,
                "snapshot_too_large: {bytes} bytes of untracked content (largest: {})",
                largest
                    .iter()
                    .map(|(path, size)| format!("{path} {size}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Deadline => write!(formatter, "the snapshot ran out of time"),
            Self::Git(detail) => write!(formatter, "snapshot git failure: {detail}"),
            Self::Io(detail) => write!(formatter, "snapshot io failure: {detail}"),
            Self::EnvironmentDenied(detail) => write!(
                formatter,
                "snapshot_environment_denied: the environment refused the write ({detail}); another context can take it"
            ),
            Self::Sandboxed => write!(
                formatter,
                "sandboxed_context: this process is sandboxed and cannot write the repository's Git directory"
            ),
        }
    }
}

impl std::error::Error for SnapshotError {}

impl From<GitError> for SnapshotError {
    fn from(error: GitError) -> Self {
        match error {
            GitError::TimedOut { .. } => Self::Deadline,
            other => {
                let detail = other.to_string();
                if denied_by_environment(&detail) {
                    Self::EnvironmentDenied(detail)
                } else {
                    Self::Git(detail)
                }
            }
        }
    }
}

impl From<std::io::Error> for SnapshotError {
    fn from(error: std::io::Error) -> Self {
        // EPERM and EACCES both read as `PermissionDenied`.
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            Self::EnvironmentDenied(error.to_string())
        } else {
            Self::Io(error.to_string())
        }
    }
}

/// A checkout whose Git registration is gone: its recorded head and the
/// repository's common directory stand in for what the registration held.
#[derive(Debug, Clone)]
pub(crate) struct Orphan {
    pub(crate) common_dir: PathBuf,
    pub(crate) head: String,
}

/// What a snapshot is taken of and why.
#[derive(Debug, Clone)]
pub(crate) struct SnapshotRequest {
    pub(crate) session_id: i64,
    pub(crate) close_reason: String,
    pub(crate) orphan: Option<Orphan>,
}

/// Private temp files, removed (with their `.lock` siblings) on every exit.
#[derive(Default)]
struct TempFiles(RefCell<Vec<PathBuf>>);

impl Drop for TempFiles {
    fn drop(&mut self) {
        for path in self.0.borrow().iter() {
            // Best effort: a file already gone is the goal, and the sweeper
            // removes any other leftover after 24 hours.
            std::fs::remove_file(path).ok();
            let mut lock = path.as_os_str().to_owned();
            lock.push(".lock");
            std::fs::remove_file(PathBuf::from(lock)).ok();
        }
    }
}

thread_local! {
    /// Test hook: treat the file system as untrusted on this thread.
    #[cfg(test)]
    static FORCE_UNTRUSTED_STAT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestoreReport {
    /// The checkout was not at the snapshot's HEAD: the state was applied on
    /// the new tip and cannot be verified against the recorded hash.
    pub(crate) base_moved: bool,
    /// The recomputed `working_tree_hash` equals the recorded one.
    pub(crate) verified: bool,
}

/// Why a restore did not finish. The snapshot ref is kept in every case.
#[derive(Debug)]
pub(crate) enum RestoreError {
    NoSnapshot,
    /// `snapshot_restore_conflicted`: the state did not apply cleanly.
    Conflicted {
        paths: Vec<String>,
    },
    /// `snapshot_restore_verify_failed`.
    VerifyFailed {
        expected: String,
        actual: String,
    },
    Snapshot(SnapshotError),
}
