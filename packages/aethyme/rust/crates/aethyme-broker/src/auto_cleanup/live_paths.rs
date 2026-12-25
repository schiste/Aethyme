//! Resolved worktree paths and the proofs that travel with a candidate.

use super::*;

/// The proof a candidate passed, as of one evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ContainmentProof {
    pub head: String,
    pub containing_commit: String,
    pub proof: String,
    /// Tracked paths proof 3 found already deleted by an interrupted
    /// removal; 0 for an intact checkout.
    pub interrupted_removal_deletions: usize,
    /// The ownership re-proof the verdict needed, if the saved spawn witness
    /// did not match exactly ([`OWNERSHIP_REPROOF_DEVICE_RENUMBER`]).
    pub ownership_reproof: Option<&'static str>,
}

/// Why a candidate is not removed in this pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotRemoved {
    Keep(String),
    /// The deep proof needs time this pass does not have.
    Defer,
}

/// The canonical git directory a checkout's `.git` resolves to. A missing
/// `.git` target is known absence; permission, malformed metadata and other
/// I/O failures remain unknown so they cannot authorize cleanup.
pub(super) fn checkout_git_dir_checked(worktree: &Path) -> Result<Option<PathBuf>, std::io::Error> {
    crate::git::checked_worktree_git_dir(worktree)
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedWorktreePath {
    pub(super) raw: PathBuf,
    pub(super) canonical_or_raw: PathBuf,
    pub(super) git_dir: Option<PathBuf>,
    pub(super) resolution_errors: Vec<String>,
}

impl ResolvedWorktreePath {
    pub(crate) fn resolve(path: &Path) -> Self {
        let (canonical_or_raw, path_error) = match std::fs::canonicalize(path) {
            Ok(path) => (path, None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Preserve the prior raw-path fallback for a genuinely missing
                // live checkout while keeping non-missing errors distinguishable.
                (path.to_path_buf(), None)
            }
            Err(error) => (
                path.to_path_buf(),
                Some(format!("worktree path could not be resolved: {error}")),
            ),
        };
        let (git_dir, git_error) = match checkout_git_dir_checked(path) {
            Ok(git_dir) => (git_dir, None),
            Err(error) => (
                None,
                Some(format!("Git directory could not be resolved: {error}")),
            ),
        };
        let resolution_errors = path_error.into_iter().chain(git_error).collect();
        Self {
            raw: path.to_path_buf(),
            canonical_or_raw,
            git_dir,
            resolution_errors,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveOverlapEvidence {
    Disjoint,
    Overlap,
    Unknown,
}

/// One page's time is split so landed proofs use at most all but
/// `1 / ABANDONMENT_RESERVE_DIVISOR` of it; the rest is kept for the
/// abandonment judgements of the sessions after them.
pub(super) const ABANDONMENT_RESERVE_DIVISOR: u32 = 3;

pub(super) fn deadline_expired(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|deadline| Instant::now() >= deadline)
}
