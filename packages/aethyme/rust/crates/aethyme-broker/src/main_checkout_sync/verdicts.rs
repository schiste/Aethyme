//! Whether being behind is worth escalating.

use super::*;

/// Whether the recorded state calls for the `main-checkout.behind` advice,
/// and the reason class to show.
pub(super) fn behind_verdict(
    state: &MainCheckoutStatus,
    config: &SyncConfig,
    now_ms: i64,
) -> Option<&'static str> {
    if left_its_branch(state) {
        return Some(SyncReason::Detached.as_str());
    }
    let behind = state.behind.unwrap_or(0);
    let threshold = config.threshold_ms();
    let since = state.last_sync_at.or(state.behind_since);
    let stale = since.is_some_and(|at| now_ms.saturating_sub(at) > threshold);
    // A fetch failing since the last success (or since it began failing,
    // when none succeeded yet) for longer than the threshold.
    let fetch_stale = state.fetch_failures > 0
        && state
            .last_fetch_at
            .or(state.fetch_failing_since)
            .is_some_and(|at| now_ms.saturating_sub(at) > threshold);
    let over = behind > config.behind_threshold_commits || (behind > 0 && stale);
    if !over && !fetch_stale {
        return None;
    }
    Some(match state.reason {
        Some(reason) => reason.as_str(),
        None if fetch_stale => SyncReason::FetchFailed.as_str(),
        None if !config.auto_sync => SyncReason::Disabled.as_str(),
        None => "not_attempted",
    })
}

/// A hold the owner chose or that the next attempt will replace is never a
/// stuck one: sync switched off, another branch checked out, `status`
/// leaving a dirty checkout to the background sync.
pub(super) fn escalates(reason: SyncReason) -> bool {
    !matches!(
        reason,
        SyncReason::Disabled | SyncReason::NotOnDefaultBranch | SyncReason::DeferredToBackground
    )
}

/// Whether a checkout the broker used to keep in step is now on no branch. A
/// sync that finds it detached stops before it can count commits, so every
/// threshold on them would stay silent for good. Readers first rule out one
/// that JJ keeps detached on purpose ([`detached_by_jj`]).
pub(super) fn left_its_branch(state: &MainCheckoutStatus) -> bool {
    state.reason == Some(SyncReason::Detached) && state.last_sync_at.is_some()
}

/// Whether JJ, not a person, detached the checkout. JJ works on a colocated
/// checkout with HEAD detached and records each move in HEAD's reflog.
pub(super) fn detached_by_jj(checkout: &GitRepo) -> bool {
    checkout
        .last_head_move()
        .is_some_and(|subject| subject == "export from jj")
}
