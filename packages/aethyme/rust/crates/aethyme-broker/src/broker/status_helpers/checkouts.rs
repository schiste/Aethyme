//! Inspecting the checkout of each session.

use super::*;

/// What `status --refresh` reads from one live session's checkout. Each
/// checkout is read once, on a worker thread, and both the dirty count and
/// the per-session advice use the result (#460): reading them serially, twice,
/// was 136 `git status` calls and thirteen seconds on a repository with
/// sixty-eight sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum CheckoutInspection {
    /// The time budget ran out first; nothing is known about this checkout.
    NotInspected,
    /// No checkout, or Git could not read it. Status never reported these.
    Unreadable,
    Read {
        dirty: Vec<String>,
        branch: String,
        head: String,
        /// Tip of the session's recorded branch. When the checkout is still
        /// on that branch it is the same as `head`; a different branch is
        /// resolved separately so status can report both sides of drift.
        recorded_branch_head: Option<String>,
    },
}

pub(super) fn checkout_inspection_error(error: crate::GitError) -> CheckoutInspection {
    match error {
        crate::GitError::TimedOut { .. } => CheckoutInspection::NotInspected,
        _ => CheckoutInspection::Unreadable,
    }
}

pub(in super::super) fn inspect_session_checkouts(
    agents: &[AgentView],
    deadline: Option<std::time::Instant>,
) -> std::collections::BTreeMap<i64, CheckoutInspection> {
    let inspections = crate::worktree_report::inspect_in_parallel(agents, |agent| {
        let expired = || deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline);
        if expired() {
            return CheckoutInspection::NotInspected;
        }
        let checkout = match GitRepo::discover(Path::new(&agent.session.worktree_path)) {
            Ok(checkout) if !expired() => checkout,
            Ok(_) => return CheckoutInspection::NotInspected,
            Err(error) => return checkout_inspection_error(error),
        };
        let branch = match checkout.current_branch() {
            Ok(branch) if !expired() => branch,
            Ok(_) => return CheckoutInspection::NotInspected,
            Err(error) => return checkout_inspection_error(error),
        };
        let dirty = match checkout.dirty_paths() {
            Ok(dirty) if !expired() => dirty,
            Ok(_) => return CheckoutInspection::NotInspected,
            Err(error) => return checkout_inspection_error(error),
        };
        let head = match checkout.head_commit() {
            Ok(head) if !expired() => head,
            Ok(_) => return CheckoutInspection::NotInspected,
            Err(error) => return checkout_inspection_error(error),
        };
        let recorded_branch_head = if branch == agent.session.branch {
            Some(head.clone())
        } else {
            let recorded_ref = format!("refs/heads/{}", agent.session.branch);
            let recorded = checkout.resolve_ref(&recorded_ref);
            if expired() {
                return CheckoutInspection::NotInspected;
            }
            recorded
        };
        CheckoutInspection::Read {
            dirty,
            branch,
            head,
            recorded_branch_head,
        }
    });
    agents
        .iter()
        .map(|agent| agent.session.id)
        .zip(inspections)
        .collect()
}
