//! Undoing a jj catch-up that left conflicts.

use super::*;

impl Broker {
    /// Undo a jj catch-up that left conflicts by reverting the one operation
    /// it made, then verify the head and the session branch are back where
    /// they were before it. `op` is `None` when no operation was recorded,
    /// which is a restore failure: nothing says what to undo.
    pub(super) fn restore_jj_session(
        &mut self,
        path: &Path,
        worktree: &GitRepo,
        session: &crate::Session,
        op: Option<&crate::session_sync::MarkedJjOp>,
        head: &str,
        pre_branch: Option<&str>,
    ) -> Result<(), String> {
        let op = require_catch_up_op(op)?;
        undo_jj_operation(path, op)?;
        let branch_ref = format!("refs/heads/{}", session.branch);
        let want = pre_branch.unwrap_or(head);
        if let Some(current) = worktree.resolve_ref(&branch_ref)
            && current != want
        {
            worktree
                .reattach_rebased_session_branch(&session.branch, &current, want)
                .map_err(|error| error.to_string())?;
        }
        if let Some(want) = pre_branch
            && worktree.resolve_ref(&branch_ref).as_deref() != Some(want)
        {
            return Err(format!("{} is not back at {want}", session.branch));
        }
        match worktree.head_commit() {
            Ok(now) if now == head => Ok(()),
            Ok(now) => Err(format!("HEAD is {now}, expected {head}")),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Revert exactly one jj operation, after checking it is the catch-up's own
/// marked rebase. `jj op restore` would reset the whole repository view, which
/// every colocated workspace shares, and so undo other sessions' work done
/// meanwhile. `op revert` needs a jj that has it. Afterwards the session's
/// change must not be divergent.
pub(crate) fn undo_jj_operation(
    path: &Path,
    op: &crate::session_sync::MarkedJjOp,
) -> Result<(), String> {
    crate::session_sync::verify_marked_jj_op(path, &op.id, &op.marker)?;
    crate::vcs::run_jj(path, &["op", "revert", &op.id])
        .map_err(|error| format!("could not revert jj operation {}: {error}", op.id))?;
    let divergent = crate::vcs::run_jj_as_recorded(
        path,
        &[
            "log",
            "-r",
            "divergent() & @",
            "--no-graph",
            "-T",
            "change_id",
        ],
    )
    .unwrap_or_default();
    if divergent.trim().is_empty() {
        Ok(())
    } else {
        Err("the session's change is divergent after the undo".into())
    }
}
