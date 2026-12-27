//! Planning and recording `start --stack-on`.

use super::*;

impl Broker {
    /// The default branch and the `owner/name` slug of its remote.
    pub(super) fn stack_repository(&self) -> Result<(TrackedDefault, String), String> {
        let default = tracked_default(self.repo_handle())
            .ok_or_else(|| "the main checkout tracks no fetched default branch".to_string())?;
        let target = self
            .repo_handle()
            .resolve_remote_target(&default.remote, None)
            .map_err(|error| format!("remote {:?}: {error}", default.remote))?;
        Ok((default, target.display_slug))
    }

    /// The one live session other than `except` working on `branch`.
    pub(crate) fn live_branch_owner(&self, branch: &str, except: i64) -> Option<i64> {
        let owners: Vec<i64> = self
            .store_ref()
            .live_sessions()
            .ok()?
            .into_iter()
            .filter(|session| {
                session.id != except && !session.status.is_closed() && session.branch == branch
            })
            .map(|session| session.id)
            .collect();
        match owners.as_slice() {
            [owner] => Some(*owner),
            _ => None,
        }
    }

    /// Resolve `start --stack-on <parent>` before any worktree exists.
    pub(crate) fn stack_start_plan(
        &self,
        parent_session_id: i64,
    ) -> Result<StackStartPlan, BrokerOpError> {
        let parent = self.store_ref().session(parent_session_id)?;
        if parent.status.is_closed() {
            return Err(BrokerOpError::StartBaseUnavailable {
                reason: format!(
                    "--stack-on {parent_session_id}: that session is closed; stack only on an \
                     open session. No worktree was created"
                ),
            });
        }
        let repo = self.repo_handle();
        let parent_tip = repo
            .resolve_ref(&format!("refs/heads/{}", parent.branch))
            .ok_or_else(|| BrokerOpError::StartBaseUnavailable {
                reason: format!(
                    "--stack-on {parent_session_id}: its branch {} does not exist. No worktree \
                     was created",
                    parent.branch
                ),
            })?;
        let parent_pushed = tracked_default(repo).is_some_and(|default| {
            repo.resolve_ref(&format!(
                "refs/remotes/{}/{}",
                default.remote, parent.branch
            ))
            .as_deref()
                == Some(parent_tip.as_str())
        });
        Ok(StackStartPlan {
            parent_session_id,
            parent_branch: parent.branch,
            parent_tip,
            parent_pushed,
        })
    }

    /// Record the stack edge for a session `start --stack-on` just created.
    pub(crate) fn record_session_stack(
        &mut self,
        session_id: i64,
        plan: &StackStartPlan,
    ) -> Result<SessionStack, BrokerOpError> {
        Ok(self.store().insert_session_stack(
            session_id,
            plan.parent_session_id,
            &plan.parent_branch,
            &plan.parent_tip,
        )?)
    }
}
