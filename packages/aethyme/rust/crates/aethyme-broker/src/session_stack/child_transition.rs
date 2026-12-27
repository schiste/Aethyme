//! Moving one child off its parent branch.

use super::*;

impl Broker {
    /// The core transition for one child still on its parent branch.
    pub(super) fn reconcile_stacked_child(
        &mut self,
        stack: &SessionStack,
        reader: &dyn PullRequestReader,
    ) -> Result<Option<String>, String> {
        if stack.base_branch != stack.parent_branch {
            return Ok(None);
        }
        let (default, repository) = self.stack_repository()?;
        let parent_closed = self
            .store_ref()
            .session(stack.parent_session_id)
            .map(|session| session.status.is_closed())
            .unwrap_or(true);
        let prs = reader.pull_requests_with_head(&repository, &stack.parent_branch)?;
        let observed = observe_parent(&prs, &stack.parent_branch, parent_closed);
        let id = stack.session_id;
        match observed.state {
            ParentState::Open => {
                if stack.parent_state != ParentState::Open {
                    self.store()
                        .set_session_stack_parent_state(id, ParentState::Open, None, None, None)
                        .map_err(|error| error.to_string())?;
                }
                Ok(None)
            }
            ParentState::Closed | ParentState::Abandoned => {
                if stack.parent_state == observed.state {
                    return Ok(None);
                }
                let number = observed.pull_request.as_ref().map(|pr| pr.number);
                self.store()
                    .set_session_stack_parent_state(id, observed.state, number, None, None)
                    .map_err(|error| error.to_string())?;
                let what = match number {
                    Some(number) => format!("pull request #{number} was closed without merging"),
                    None => "session closed with no merged pull request".to_string(),
                };
                let message = format!(
                    "Parent session {}'s {what}. Nothing was retargeted: this session still \
                     targets {}. Choose: carry the parent's commits onto {} with `aethyme broker \
                     sync --session {id} --unstack`, or stop this work with `aethyme broker \
                     finish --session {id}`.",
                    stack.parent_session_id, stack.parent_branch, default.branch
                );
                self.leave_stack_note(id, &message, observed.state.as_str());
                Ok(Some(message))
            }
            ParentState::Merged => {
                let merged = observed
                    .pull_request
                    .ok_or_else(|| "a merged parent without its pull request".to_string())?;
                // Any unanswered lookup aborts: the child is retried next time
                // rather than moved onto a branch that may itself have merged.
                let mut new_base =
                    nearest_unmerged_base(&merged.base_branch, &default.branch, |branch| {
                        merged_into_via(reader, &repository, branch)
                    })?;
                let child_branch = self
                    .store_ref()
                    .session(id)
                    .map(|session| session.branch)
                    .map_err(|error| error.to_string())?;
                let child_pr = own_open_pull_request(
                    reader.pull_requests_with_head(&repository, &child_branch)?,
                );
                let cross_session = if new_base == default.branch {
                    None
                } else {
                    self.live_branch_owner(&new_base, id)
                };
                let mut moved_by_other = false;
                if let Some(child_pr) = &child_pr {
                    let mut effects = BrokerPullRequestBases {
                        broker: &mut *self,
                        reader,
                    };
                    if let RetargetOutcome::MovedByOther { current } = retarget_confirmed(
                        &mut effects,
                        id,
                        &repository,
                        child_pr.number,
                        &stack.parent_branch,
                        &new_base,
                        cross_session,
                    )? {
                        // Someone chose another base: record theirs, write nothing.
                        moved_by_other = true;
                        new_base = current;
                    }
                }
                // `sync --unstack` may have moved the stack meanwhile: its
                // choice stands.
                if !self.stack_still_on_parent(id, &stack.parent_branch)? {
                    return Ok(None);
                }
                self.store()
                    .set_session_stack_parent_state(
                        id,
                        ParentState::Merged,
                        Some(merged.number),
                        Some(&merged.head_oid),
                        merged.merge_commit.as_deref(),
                    )
                    .map_err(|error| error.to_string())?;
                self.store()
                    .set_session_stack_base(id, &new_base)
                    .map_err(|error| error.to_string())?;
                let retargeted = match &child_pr {
                    Some(pr) if moved_by_other => format!(
                        "This session's pull request #{} had already been moved to {new_base} \
                         by someone else, so the broker left it there.",
                        pr.number
                    ),
                    Some(pr) => format!(
                        "This session's pull request #{} now targets {new_base} (was {}).",
                        pr.number, stack.parent_branch
                    ),
                    None => format!(
                        "This session has no open pull request; its next one will target \
                         {new_base}."
                    ),
                };
                let message = format!(
                    "Parent session {}'s pull request #{} merged (merged head {}, merge commit \
                     {}). {retargeted} Run `aethyme broker sync --session {id}` to integrate \
                     {new_base}, then `aethyme broker push --session {id}`.",
                    stack.parent_session_id,
                    merged.number,
                    merged.head_oid,
                    merged.merge_commit.as_deref().unwrap_or("unknown"),
                );
                self.leave_stack_note(id, &message, "merged");
                Ok(Some(message))
            }
        }
    }

    /// Whether the stored stack still follows its parent branch.
    fn stack_still_on_parent(&self, session_id: i64, parent_branch: &str) -> Result<bool, String> {
        Ok(self
            .store_ref()
            .session_stack(session_id)
            .map_err(|error| error.to_string())?
            .is_some_and(|stack| stack.base_branch == parent_branch))
    }
}
