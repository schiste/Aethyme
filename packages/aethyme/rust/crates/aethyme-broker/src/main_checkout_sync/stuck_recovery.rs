//! Verdicts and commands for a checkout that is stuck.

use super::*;

/// [`detached_by_jj`] for a recorded state: no Git unless it says detached.
pub(super) fn state_detached_by_jj(state: &MainCheckoutStatus, main_root: &Path) -> bool {
    left_its_branch(state)
        && GitRepo::discover(main_root).is_ok_and(|checkout| detached_by_jj(&checkout))
}

/// What the checkout is doing while on no branch, and the command that puts
/// it back on its default branch, when that branch is known. The switch
/// refuses rather than overwrite local changes, and while a merge or rebase
/// is unfinished.
pub(super) fn left_branch_recovery(main_root: &Path) -> (String, Option<String>) {
    let checkout = GitRepo::discover(main_root).ok();
    let operation = checkout
        .as_ref()
        .and_then(|checkout| checkout.in_progress_operation().ok().flatten())
        .map_or_else(String::new, |operation| format!(", and {operation} there"));
    let branch = checkout
        .as_ref()
        .and_then(GitRepo::upstream_default)
        .and_then(|(upstream, _)| upstream.split_once('/').map(|(_, name)| name.to_string()));
    (
        operation,
        branch.map(|branch| {
            format!(
                "git -C {} switch {}",
                crate::broker::shell_quote(&main_root.to_string_lossy()),
                crate::broker::shell_quote(&branch)
            )
        }),
    )
}

/// How long a stuck checkout has been held, when it is stuck: behind its
/// upstream, held for a reason that does not resolve itself, and either
/// behind for more than `stuck_hold_hours` (measured from `behind_since`,
/// which marks the first time it fell behind, not the last attempt) or more
/// than `stuck_behind_commits` commits behind.
pub(super) fn stuck_verdict(
    state: &MainCheckoutStatus,
    config: &SyncConfig,
    now_ms: i64,
) -> Option<i64> {
    if left_its_branch(state) {
        return Some(
            state
                .last_sync_at
                .map_or(0, |at| now_ms.saturating_sub(at).max(0)),
        );
    }
    let behind = state.behind.unwrap_or(0);
    let reason = state.reason?;
    if behind == 0 || !escalates(reason) || state.last_result.as_deref() != Some("held") {
        return None;
    }
    let held_ms = state
        .behind_since
        .map_or(0, |since| now_ms.saturating_sub(since));
    (held_ms > config.stuck_hold_ms() || behind > config.stuck_behind_commits).then_some(held_ms)
}

/// The recovery commands for a stuck checkout. For the holds that only a
/// person's local work causes (local changes in the update's way, commits of
/// its own) one command does the whole recovery: it saves every commit and
/// local change to a rescue branch and bundle, then moves the checkout. It
/// plans first and changes nothing without `--apply`; it works from any
/// worktree of the repository.
pub(super) fn stuck_recovery_commands(state: &MainCheckoutStatus) -> Vec<String> {
    match state.reason {
        Some(SyncReason::LocalChangesOverlap | SyncReason::LocalCommits) => vec![
            format!("{RESCUE_COMMAND}   # plan: what would be saved and moved; changes nothing"),
            format!(
                "{RESCUE_COMMAND} --apply   # saves every commit and local change to a rescue branch and a bundle, then moves the checkout to its upstream"
            ),
        ],
        _ => Vec::new(),
    }
}
