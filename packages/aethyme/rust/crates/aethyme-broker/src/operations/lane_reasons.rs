//! Why a push takes the wide lane.

use super::*;

/// Why a push that did not arrive in the strict spelling holds the wide
/// lane. `broker push` falls back to `push <remote> <sha>:refs/heads/<own
/// branch>` when its own check refuses the lane; re-asking that check names
/// the reason here, where it is journaled.
pub(super) fn wide_push_lane_reason(
    main_root: &Path,
    cwd: &Path,
    args: &[String],
    own_session: Option<&crate::types::Session>,
) -> &'static str {
    if args
        .iter()
        .any(|argument| argument.starts_with("--force-with-lease"))
    {
        return git_scopes::LANE_FORCE_WITH_LEASE;
    }
    let Some(strict) = git_scopes::strict_equivalent_of_plain_push(args) else {
        return git_scopes::LANE_NOT_STRICT_SPELLING;
    };
    let Some(session) = own_session else {
        return git_scopes::LANE_NO_LIVE_SESSION;
    };
    let own_branch = format!("refs/heads/{}", session.branch);
    if git_scopes::strict_push_destination(&strict).as_deref() != Some(own_branch.as_str()) {
        return git_scopes::LANE_NOT_SESSION_BRANCH;
    }
    session_branch_push_lane(main_root, cwd, &strict)
        .err()
        .unwrap_or(git_scopes::LANE_NOT_STRICT_SPELLING)
}

/// A `pre-push` hook widens a session push only because the repository opted
/// out; name the opt-out rather than the hook.
pub(super) fn session_lane_reason(error: &BrokerOpError, hooks_hold_lock: bool) -> &'static str {
    match git_scopes::lane_unavailable_code(error) {
        "pre_push_hook" if hooks_hold_lock => git_scopes::LANE_SESSION_HOOKS_HOLD_LOCK,
        code => code,
    }
}
