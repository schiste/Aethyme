//! The checkout identity a submit requires, and the subject it records.

use super::*;

pub(crate) fn require_session_checkout_identity(
    session: &crate::Session,
    checkout: &GitRepo,
    expected_head: Option<&str>,
) -> Result<String, BrokerOpError> {
    let actual_branch = checkout.current_branch()?;
    let actual_head = checkout.head_commit()?;
    // On the recorded branch the checkout's HEAD is that branch's tip, so
    // resolve the recorded ref only when they differ. This is the rule status
    // uses, and it keeps a session adopted on a detached checkout (recorded
    // branch `HEAD`, as routed reviews are) from failing `refs/heads/HEAD`.
    let recorded_branch_head = if actual_branch == session.branch {
        Some(actual_head.clone())
    } else {
        checkout.resolve_ref(&format!("refs/heads/{}", session.branch))
    };
    let branch_drifted = actual_branch != session.branch;
    if branch_drifted || expected_head.is_some_and(|expected| expected != actual_head) {
        return Err(BrokerOpError::SessionCheckoutDrift {
            session_id: session.id,
            recorded_branch: session.branch.clone().into_boxed_str(),
            actual_branch: actual_branch.into_boxed_str(),
            expected_head: expected_head.map(|head| head.to_string().into_boxed_str()),
            actual_head: actual_head.into_boxed_str(),
            recorded_branch_head: recorded_branch_head.map(String::into_boxed_str),
        });
    }
    Ok(actual_head)
}

pub(super) fn promotion_subject(session_id: i64, task: Option<&str>) -> String {
    let prefix = format!("chore(broker): promote session {session_id} (");
    let suffix = ")";
    // A subject is one line: a multi-line task contributes its first line.
    let task = task
        .and_then(|task| task.lines().next())
        .map(str::trim)
        .filter(|task| !task.is_empty())
        .unwrap_or("no task");
    let task_budget =
        PROMOTION_SUBJECT_MAX_CHARS.saturating_sub(prefix.chars().count() + suffix.chars().count());
    let task = if task.chars().count() <= task_budget {
        task.to_string()
    } else {
        // ASCII, so a hook that counts UTF-16 units sees the same length.
        let marker = "...";
        let visible_chars = task_budget.saturating_sub(marker.len());
        let shortened = task.chars().take(visible_chars).collect::<String>();
        format!("{}{marker}", shortened.trim_end())
    };

    format!("{prefix}{task}{suffix}")
}
