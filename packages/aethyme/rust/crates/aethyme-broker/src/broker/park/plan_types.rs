//! What a park plan and a restore carry, and the test-only check switches.

use super::*;

impl ParkRefusal {
    /// The refusal a failed snapshot is.
    pub(super) fn from_snapshot(error: &super::super::snapshot::SnapshotError) -> Self {
        match error.cause() {
            "nested_repository" => Self::SnapshotNestedRepository,
            "index_flags" => Self::SnapshotIndexFlags,
            "submodule_unsaved" => Self::SnapshotSubmoduleUnsaved,
            "too_large" => Self::SnapshotTooLarge,
            "environment_denied" => Self::SnapshotEnvironmentDenied,
            "deadline" if !neutered(ParkCheck::DeadlineBackoff) => Self::SnapshotDeadline,
            _ => Self::SnapshotFailed,
        }
    }
}

/// One check of the rule that a test can skip.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParkCheck {
    Stale,
    Operation,
    ProcessUse,
    IdleActivity,
    ExplicitLease,
    WorktreeState,
    AcceptExisting,
    BranchCleanup,
    IdentityProof,
    MoveBudget,
    ClaimTreeRecheck,
    SnapshotBudget,
    DeadlineBackoff,
}

/// Skip every check in `checks` on this thread until cleared (tests only).
#[cfg(test)]
pub(crate) fn neuter_for_test(checks: &[ParkCheck]) {
    NEUTERED.with(|neutered| *neutered.borrow_mut() = checks.to_vec());
}

#[cfg(test)]
pub(super) fn neutered(check: ParkCheck) -> bool {
    NEUTERED.with(|neutered| neutered.borrow().contains(&check))
}

#[cfg(not(test))]
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub(super) enum ParkCheck {
    Stale,
    Operation,
    ProcessUse,
    IdleActivity,
    ExplicitLease,
    WorktreeState,
    AcceptExisting,
    BranchCleanup,
    IdentityProof,
    MoveBudget,
    ClaimTreeRecheck,
    SnapshotBudget,
    DeadlineBackoff,
}

#[cfg(not(test))]
pub(super) const fn neutered(_check: ParkCheck) -> bool {
    false
}

/// What a judgement proved, and then what the snapshot holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParkPlan {
    /// The checkout's HEAD; once the snapshot is taken, the snapshot's.
    pub head: String,
    pub worktree: PathBuf,
    /// The session may have unsaved work parked: stale or idle for
    /// [`PARK_IDLE_AFTER_MS`], and its files quiet that long.
    pub idle_quiet: bool,
    /// The snapshot's envelope and `working_tree_hash` once it is taken.
    pub snapshot: Option<(String, String)>,
    /// The snapshot holds more than its HEAD, or the HEAD is off the branch.
    pub dirty: bool,
}

/// A restored checkout, for the command's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParkRestore {
    pub path: PathBuf,
    pub head: String,
    /// What the checkout was recreated from.
    pub source: &'static str,
    /// The command that rebuilds the dependencies a restore never brings
    /// back, when the repository declares a preparation.
    pub next_action: Option<String>,
    /// The restore from the snapshot, when the park held unsaved work: its
    /// status and next step are the retired checkout's (`restore.snapshot`).
    pub snapshot: Option<super::super::retire::CheckoutRestored>,
}

impl ParkRestore {
    /// The lines printed after a restore.
    pub(crate) fn lines(&self, session_id: i64) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(snapshot) = &self.snapshot {
            // The snapshot's own warnings (conflicts, a moved base, commits
            // off the branch) come first; its closing and dependency lines
            // are replaced by ours.
            lines.extend(snapshot.lines().into_iter().filter(|line| {
                !line.starts_with("Restored the checkout at ")
                    && !line.starts_with("Dependencies are not restored")
            }));
        }
        lines.push(format!(
            "Restored the parked checkout of session {session_id} at {} from {} (HEAD {}).",
            self.path.display(),
            self.source,
            self.head
        ));
        if let Some(next) = &self.next_action {
            lines.push(format!(
                "Dependencies are not restored; prepare the session again before building or testing: {next}"
            ));
        }
        lines
    }
}
