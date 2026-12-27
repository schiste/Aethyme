//! Telling an interrupted removal from uncommitted work.

use super::*;

/// Proof 3 without the ignored-path listing: no uncommitted or untracked
/// path, no merge, rebase or similar in progress, and no stash made on
/// `branch`. The status listing stops at the first change.
pub(crate) fn uncommitted_reason(
    worktree: &Path,
    branch: Option<&str>,
    main_root: &Path,
    policy: &AutoCleanupPolicy,
) -> Result<Option<String>, String> {
    uncommitted_verdict(worktree, branch, main_root, policy, TrackedDeletions::Keep)
        .map(|(reason, _)| reason)
}

/// How proof 3 treats a checkout whose only changes are tracked deletions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrackedDeletions {
    /// Like any other uncommitted change (`finish`, the landed lane).
    Keep,
    /// Automatic removal: resumable only when the broker recorded that it
    /// had started removing this checkout at this HEAD (`marked`); kept
    /// under a distinct reason otherwise, so such checkouts are countable.
    Automatic { marked: bool },
}

/// Proof 3 for automatic removal of a closed checkout: [`unclean_reason`],
/// except that a checkout the broker itself had started removing (a
/// recorded removal attempt for this path, owner and HEAD: `marked`) and
/// that the stopped removal left part-deleted (see
/// [`interrupted_removal_deletions`]) is not kept for its missing tracked
/// files. Without the record a pure deletion is somebody's change and keeps
/// the checkout, as before. Returns the keep reason, or `None` and how many
/// tracked paths were already gone. The caller must still prove HEAD
/// contained: that is what makes every missing file recoverable.
pub(crate) fn unclean_reason_resuming_interrupted_removal(
    worktree: &Path,
    branch: Option<&str>,
    main_root: &Path,
    policy: &AutoCleanupPolicy,
    marked: bool,
) -> Result<(Option<String>, usize), String> {
    let (reason, deleted) = timed(CheckKind::Status, || {
        uncommitted_verdict(
            worktree,
            branch,
            main_root,
            policy,
            TrackedDeletions::Automatic { marked },
        )
    })?;
    if reason.is_some() {
        return Ok((reason, 0));
    }
    Ok((
        timed(CheckKind::Ignored, || {
            ignored_content_reason(worktree, policy)
        })?,
        deleted,
    ))
}

/// Of a checkout's porcelain v1 `-z` status, the tracked paths a removal
/// that stopped part-way deleted, when that is all the listing holds.
///
/// Every entry must be ` D`: deleted from the working tree while the index
/// still matches HEAD for that path, so the missing content is exactly
/// HEAD's. Any staged change, modification, rename, type change or
/// untracked path (Finder's `.DS_Store` aside unless `strict`) returns
/// `None`, as does a deletion of less than a quarter of the `tracked` paths.
/// This shape alone proves nothing about who deleted the files: the caller
/// also requires the broker's recorded removal attempt.
pub(crate) fn interrupted_removal_deletions(
    status_z: &str,
    tracked: usize,
    strict: bool,
) -> Option<usize> {
    let mut deleted = 0usize;
    for entry in status_z.split('\0').filter(|entry| !entry.is_empty()) {
        if !strict && entry.starts_with("?? ") && entry[3..].rsplit('/').next() == Some(".DS_Store")
        {
            continue;
        }
        if entry.len() > 3 && entry.starts_with(" D ") {
            deleted += 1;
            continue;
        }
        return None;
    }
    (deleted > 0 && deleted.saturating_mul(4) >= tracked).then_some(deleted)
}

/// [`interrupted_removal_deletions`] against the checkout's index. A
/// checkout tracking a submodule is never treated as interrupted: removing
/// it could take the submodule's own unpushed history with it.
pub(super) fn interrupted_removal_in(
    worktree: &Path,
    status_z: &str,
    strict: bool,
) -> Option<usize> {
    let staged = git(
        worktree,
        &["--no-optional-locks", "ls-files", "-z", "--stage"],
    )
    .ok()?;
    interrupted_removal_against_index(status_z, &staged, strict)
}
