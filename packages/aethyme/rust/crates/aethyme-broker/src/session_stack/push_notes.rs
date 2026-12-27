//! The pull-request base and the notes left for children.

use super::*;

impl Broker {
    /// The base a stacked session's new pull request targets, or `None` for
    /// an unstacked session (or one already moved onto the default branch).
    pub(crate) fn stacked_pull_request_base(
        &self,
        session_id: i64,
        default: &TrackedDefault,
    ) -> Result<Option<StackedPullRequestBase>, BrokerOpError> {
        let Some(stack) = self.store_ref().session_stack(session_id)? else {
            return Ok(None);
        };
        if stack.base_branch == default.branch {
            return Ok(None);
        }
        let compare_ref = format!("refs/remotes/{}/{}", default.remote, stack.base_branch);
        if self.repo_handle().resolve_ref(&compare_ref).is_none() {
            return Err(BrokerOpError::SessionPushRefused {
                reason: format!(
                    "session {session_id} is stacked on {} (session {}), which is not on {} yet, \
                     so its pull request has no base to target; publish the parent first with \
                     `aethyme broker push --session {}`, then retry. Nothing was pushed",
                    stack.base_branch,
                    stack.parent_session_id,
                    default.remote,
                    stack.parent_session_id
                ),
            });
        }
        let parent_pr = self
            .store_ref()
            .session_pull_request_merges(stack.parent_session_id)
            .ok()
            .and_then(|links| {
                links
                    .iter()
                    .filter(|(_, _, merged)| merged.is_none())
                    .map(|(_, number, _)| *number)
                    .max()
                    .or(stack.parent_pr_number)
            });
        Ok(Some(StackedPullRequestBase {
            cross_session: self.live_branch_owner(&stack.base_branch, session_id),
            base_branch: stack.base_branch,
            compare_ref,
            parent_session_id: stack.parent_session_id,
            parent_pr,
        }))
    }

    /// After a parent session pushed `head`, tell each open child still on
    /// the parent branch, once per new tip. Best-effort: the push happened.
    pub(crate) fn note_stack_children_after_push(&mut self, parent_session_id: i64, head: &str) {
        let Ok(children) = self.store_ref().session_stack_children(parent_session_id) else {
            return;
        };
        for child in children {
            if child.base_branch != child.parent_branch
                || child.last_parent_tip.as_deref() == Some(head)
                || !self
                    .store_ref()
                    .session(child.session_id)
                    .is_ok_and(|session| !session.status.is_closed())
            {
                continue;
            }
            let message = format!(
                "Parent session {parent_session_id} pushed {} (new tip {head}). Bring its commits \
                 in with `aethyme broker sync --session {}`, then `aethyme broker push --session \
                 {}`.",
                child.parent_branch, child.session_id, child.session_id
            );
            crate::warn_unrecorded(
                "note a parent push to a stacked session",
                self.store()
                    .record_automation_note(
                        NOTE_SENDER,
                        child.session_id,
                        &message,
                        Some(&format!("stack-parent-advance:{head}")),
                    )
                    .map(|_| ()),
            );
            crate::warn_unrecorded(
                "record the parent tip a stacked session was told about",
                self.store()
                    .set_session_stack_parent_tip_seen(child.session_id, head),
            );
        }
    }

    pub(super) fn leave_stack_note(&mut self, session_id: i64, message: &str, kind: &str) {
        crate::warn_unrecorded(
            "leave a stacked session its parent's outcome",
            self.store()
                .record_automation_note(
                    NOTE_SENDER,
                    session_id,
                    message,
                    Some(&format!("stack-parent-{kind}")),
                )
                .map(|_| ()),
        );
    }
}
