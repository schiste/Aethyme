//! What was last told, and whether it is due again.

use super::*;

pub(super) fn load(path: &Path) -> Delivered {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(super) fn due(
    delivered: &Delivered,
    session: &Session,
    head: Option<&str>,
    moment: Moment,
) -> Option<Why> {
    if moment == Moment::ContextStart {
        return Some(Why::ContextStart);
    }
    if delivered
        .task
        .as_deref()
        .is_some_and(|told| told != session.task.as_deref().unwrap_or_default())
    {
        return Some(Why::Changed);
    }
    // Before any delivery, the session's own base says whether work landed.
    let last = delivered.head.as_deref().or(session.diff_base.as_deref());
    (moment == Moment::Prompt && head.is_some() && last.is_some() && head != last)
        .then_some(Why::BranchMoved)
}
