//! The stacked pull-request body and next action.

use super::*;

/// The body of a stacked pull request: a stack banner above the composed body.
pub(crate) fn stacked_pull_request_body(
    body: &str,
    base: &StackedPullRequestBase,
    default_branch: &str,
) -> String {
    let parent = match base.parent_pr {
        Some(number) => format!("#{number} (`{}`)", base.base_branch),
        None => format!(
            "`{}` (session {})",
            base.base_branch, base.parent_session_id
        ),
    };
    format!(
        "> Stacked on {parent}: review and merge that pull request first. When it merges, the \
         broker retargets this pull request onto `{default_branch}` (or the nearest unmerged \
         ancestor).\n\n{body}"
    )
}

/// The one next action a stacked session needs, if any.
pub(crate) fn stack_next_action(
    stack: &SessionStack,
    diff_base: Option<&str>,
    default_branch: &str,
) -> Option<String> {
    let id = stack.session_id;
    let parent = stack.parent_session_id;
    let still_on_parent = stack.base_branch == stack.parent_branch;
    let on_parent_tip = diff_base.is_some_and(|base| {
        base == stack.parent_tip || Some(base) == stack.last_parent_tip.as_deref()
    });
    match stack.parent_state {
        ParentState::Closed | ParentState::Abandoned if still_on_parent => Some(format!(
            "parent session {parent}'s pull request was closed without merging or the session was \
             abandoned; nothing was retargeted. Choose: carry its commits onto {default_branch} \
             with `aethyme broker sync --session {id} --unstack`, or stop this work with \
             `aethyme broker finish --session {id}`"
        )),
        ParentState::Merged if on_parent_tip => Some(format!(
            "parent session {parent}'s pull request merged and this session now targets {}; run \
             `aethyme broker sync --session {id}`, then `aethyme broker push --session {id}`",
            stack.base_branch
        )),
        ParentState::Open
            if still_on_parent
                && stack
                    .last_parent_tip
                    .as_deref()
                    .is_some_and(|tip| Some(tip) != diff_base) =>
        {
            Some(format!(
                "parent session {parent} pushed new commits; run `aethyme broker sync --session \
                 {id}` to bring them in"
            ))
        }
        _ => None,
    }
}
