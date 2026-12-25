//! Catching a jj worktree up by merge.

use super::*;

pub(super) fn merge_jj_worktree(
    worktree: &GitRepo,
    head: &str,
    target: &str,
    message: &str,
) -> Result<(), String> {
    let snapshot = crate::vcs::run_jj(
        worktree.root(),
        &["diff", "--from", head, "--to", "@", "--summary"],
    )?;
    let uncommitted = worktree
        .uncommitted_summary()
        .map_err(|error| error.to_string())?;
    if !snapshot.trim().is_empty()
        || !uncommitted.modified.is_empty()
        || !uncommitted.untracked.is_empty()
    {
        return Err("merging a published or shared JJ session requires a clean working copy; commit or set aside its changes, then sync".to_owned());
    }
    worktree
        .merge_commit_no_edit(target, message)
        .inspect_err(|_| {
            crate::warn_unrecorded("abort a failed JJ session merge", worktree.abort_merge());
        })
        .map_err(|error| error.to_string())
}
