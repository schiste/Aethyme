//! The stack as `status` shows it.

use super::*;

impl Broker {
    /// The stack around one session for `status --json`, or `None` when it
    /// is neither stacked nor a parent of an open session. Read-only and
    /// offline: pull-request states are the broker's recorded ones.
    pub(crate) fn session_stack_view(&self, session_id: i64) -> Option<Value> {
        let store = self.store_ref();
        let stack = store.session_stack(session_id).ok().flatten();
        let children: Vec<SessionStack> = store
            .session_stack_children(session_id)
            .ok()
            .unwrap_or_default()
            .into_iter()
            .filter(|child| {
                store
                    .session(child.session_id)
                    .is_ok_and(|session| !session.status.is_closed())
            })
            .collect();
        if stack.is_none() && children.is_empty() {
            return None;
        }
        let default_branch = tracked_default(self.repo_handle())
            .map(|default| default.branch)
            .unwrap_or_default();
        let recorded_pr = |id: i64| -> Value {
            let links = store
                .session_pull_request_merges(id)
                .ok()
                .unwrap_or_default();
            match links.iter().max_by_key(|(_, number, _)| *number) {
                Some((_, number, merged)) => {
                    let state = if merged.is_some() {
                        "merged"
                    } else {
                        "unmerged"
                    };
                    json!({"number": number, "state": state})
                }
                None => Value::Null,
            }
        };
        let session = store.session(session_id).ok();
        let child_records: Vec<Value> = children
            .iter()
            .map(|child| {
                let branch = store
                    .session(child.session_id)
                    .map(|session| session.branch)
                    .unwrap_or_default();
                json!({
                    "session_id": child.session_id,
                    "branch": branch,
                    "base_branch": child.base_branch,
                    "pull_request": recorded_pr(child.session_id),
                })
            })
            .collect();
        let mut view = json!({
            "pull_request": recorded_pr(session_id),
            "children": child_records,
            "data": "recorded",
        });
        if let Some(stack) = &stack {
            let parent_pr = match stack.parent_pr_number {
                Some(number) => json!({"number": number, "state": stack.parent_state}),
                None => recorded_pr(stack.parent_session_id),
            };
            view["parent"] = json!({
                "session_id": stack.parent_session_id,
                "branch": stack.parent_branch,
                "started_from": stack.parent_tip,
                "state": stack.parent_state,
                "pull_request": parent_pr,
                "merged_head": stack.parent_merged_head,
                "merge_commit": stack.parent_merge_commit,
            });
            view["base_branch"] = json!(stack.base_branch);
            view["retargeted_at"] = json!(stack.retargeted_at);
            if let Some(action) = stack_next_action(
                stack,
                session.as_ref().and_then(|s| s.diff_base.as_deref()),
                &default_branch,
            ) {
                view["next_action"] = json!(action);
            }
        }
        Some(view)
    }

    /// Every open stacked session for the repository view of `status`, or
    /// `None` when there is none.
    pub(crate) fn repository_stack_view(&self) -> Option<Value> {
        let store = self.store_ref();
        let stacks = store.open_session_stacks().ok()?;
        if stacks.is_empty() {
            return None;
        }
        let default_branch = tracked_default(self.repo_handle())
            .map(|default| default.branch)
            .unwrap_or_default();
        let mut by_parent: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
        let records: Vec<Value> = stacks
            .iter()
            .map(|stack| {
                by_parent
                    .entry(stack.parent_session_id)
                    .or_default()
                    .push(stack.session_id);
                let diff_base = store
                    .session(stack.session_id)
                    .ok()
                    .and_then(|session| session.diff_base);
                let mut record = json!({
                    "session_id": stack.session_id,
                    "parent_session_id": stack.parent_session_id,
                    "parent_branch": stack.parent_branch,
                    "base_branch": stack.base_branch,
                    "parent_state": stack.parent_state,
                });
                if let Some(action) =
                    stack_next_action(stack, diff_base.as_deref(), &default_branch)
                {
                    record["next_action"] = json!(action);
                }
                record
            })
            .collect();
        let attention = records
            .iter()
            .filter(|record| record.get("next_action").is_some())
            .count();
        Some(json!({
            "count": records.len(),
            "needs_attention": attention,
            "parents": by_parent.len(),
            "records": records,
        }))
    }
}
