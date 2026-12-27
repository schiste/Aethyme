//! Following and leaving the parent branch.

use super::*;

impl Broker {
    /// The branch `sync` follows for a stacked session, and whether it must
    /// merge (never rebase) because the parent merged under it.
    pub(crate) fn stack_sync_branch(&self, session_id: i64) -> Option<(String, bool)> {
        let stack = self.store_ref().session_stack(session_id).ok()??;
        Some((stack.base_branch, stack.parent_state == ParentState::Merged))
    }

    /// `sync --unstack`: move a stacked session onto the default branch,
    /// retargeting its open pull request (confirmed by a fresh read). The
    /// parent's commits stay in this session's branch.
    pub(crate) fn unstack_session(
        &mut self,
        session_id: i64,
        reader: &dyn PullRequestReader,
    ) -> Result<String, BrokerOpError> {
        let refused = |reason: String| BrokerOpError::SessionSyncRefused { reason };
        let stack = self
            .store_ref()
            .session_stack(session_id)?
            .ok_or_else(|| refused(format!("session {session_id} is not stacked on a session")))?;
        let (default, repository) = self.stack_repository().map_err(refused)?;
        if stack.base_branch == default.branch {
            return Ok(format!(
                "session {session_id} already targets {}",
                default.branch
            ));
        }
        let branch = self.store_ref().session(session_id)?.branch;
        let child_pr = own_open_pull_request(
            reader
                .pull_requests_with_head(&repository, &branch)
                .map_err(refused)?,
        );
        if let Some(pr) = &child_pr {
            let mut effects = BrokerPullRequestBases {
                broker: &mut *self,
                reader,
            };
            let outcome = retarget_confirmed(
                &mut effects,
                session_id,
                &repository,
                pr.number,
                &stack.base_branch,
                &default.branch,
                None,
            )
            .map_err(refused)?;
            if let RetargetOutcome::MovedByOther { current } = outcome {
                return Err(refused(format!(
                    "pull request #{} targets {current}, not {} or {}: someone moved it, so \
                     nothing was changed. Move it back, or leave the stack as it is",
                    pr.number, stack.base_branch, default.branch
                )));
            }
        }
        self.store()
            .set_session_stack_base(session_id, &default.branch)?;
        Ok(match child_pr {
            Some(pr) => format!(
                "unstacked from {}: pull request #{} now targets {}",
                stack.parent_branch, pr.number, default.branch
            ),
            None => format!(
                "unstacked from {}: the next pull request will target {}",
                stack.parent_branch, default.branch
            ),
        })
    }
}
