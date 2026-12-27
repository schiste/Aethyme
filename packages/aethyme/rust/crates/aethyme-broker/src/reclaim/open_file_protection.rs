//! Keeping worktrees that have open files, or may have.

use super::*;

/// Keep a worktree candidate when a complete snapshot attributes an open path
/// to a process. The reason retains enough identity to find the process and
/// file during a cleanup review.
pub(crate) fn protect_worktrees_with_open_file_uses(
    candidates: &mut [ReclaimCandidate],
    open_files: &[OpenFileUse],
) {
    for candidate in candidates
        .iter_mut()
        .filter(|candidate| candidate.reclaimable)
    {
        if let Some(open) = open_file_use_for_worktree(&candidate.worktree, open_files) {
            candidate.reclaimable = false;
            candidate.reason = open_file_use_reason(open);
        }
    }
}

/// Keep all otherwise-reclaimable candidates when process use could not be
/// checked. The failure reason is deliberately bounded and is not evidence
/// that a worktree is idle.
pub(crate) fn protect_worktrees_when_open_file_snapshot_is_incomplete(
    candidates: &mut [ReclaimCandidate],
    reason: &str,
    observed: &[OpenFileUse],
) {
    for candidate in candidates
        .iter_mut()
        .filter(|candidate| candidate.reclaimable)
    {
        candidate.reclaimable = false;
        candidate.reason = incomplete_open_file_reason(
            reason,
            open_file_use_for_worktree(&candidate.worktree, observed),
        );
    }
}

pub(crate) fn open_file_snapshot_blocker_for_worktree(
    snapshot: &OpenFileSnapshot,
    worktree: &Path,
) -> Option<String> {
    match snapshot {
        OpenFileSnapshot::Complete(open_files) => {
            open_file_use_for_worktree(worktree, open_files).map(open_file_use_reason)
        }
        OpenFileSnapshot::Incomplete { reason, observed } => Some(incomplete_open_file_reason(
            reason,
            open_file_use_for_worktree(worktree, observed),
        )),
    }
}

/// Report process use of one session worktree. For a live task holder only,
/// its exact `cwd` directory record is harmless to metadata retirement: the
/// checkout itself remains protected from physical removal by the normal
/// cleanup checks. Every other descriptor, and every incomplete inventory,
/// blocks retirement.
pub(crate) fn open_file_snapshot_blocker_for_session_worktree(
    snapshot: &OpenFileSnapshot,
    worktree: &Path,
    live_holder_pid: Option<i64>,
) -> Option<String> {
    let canonical = std::fs::canonicalize(worktree).ok();
    let is_under_worktree = |open: &OpenFileUse| {
        open.path.starts_with(worktree)
            || canonical
                .as_ref()
                .is_some_and(|canonical| open.path.starts_with(canonical))
    };
    let is_holder_cwd = |open: &OpenFileUse| {
        live_holder_pid == Some(i64::from(open.pid))
            && open.descriptor == "cwd"
            && open.file_type.as_deref() == Some("DIR")
            && canonical
                .as_ref()
                .is_some_and(|canonical| open.path == *canonical)
    };
    match snapshot {
        OpenFileSnapshot::Complete(open_files) => open_files
            .iter()
            .find(|open| is_under_worktree(open) && !is_holder_cwd(open))
            .map(open_file_use_reason),
        OpenFileSnapshot::Incomplete { reason, observed } => Some(incomplete_open_file_reason(
            reason,
            observed
                .iter()
                .find(|open| is_under_worktree(open) && !is_holder_cwd(open)),
        )),
    }
}
