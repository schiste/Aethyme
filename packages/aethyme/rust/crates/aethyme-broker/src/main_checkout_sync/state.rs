//! Reading and saving the sync state.

use super::*;

/// The recorded state, `None` when no attempt has been recorded.
pub(crate) fn load_state(store: &crate::BrokerStore) -> Option<MainCheckoutStatus> {
    store
        .meta_get(STATE_META_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
}

/// The recorded state, checked against the checkout's actual HEAD. The record
/// is the last attempt's, so a checkout moved by hand (or by another tool)
/// would keep reporting the old hold. When the recorded `head` differs from
/// the real one, re-measure against the already-fetched upstream (no fetch,
/// no checkout change) and record the truth: `current` with zero behind when
/// HEAD is at the upstream, else the new counts with the hold kept.
pub(crate) fn load_current_state(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Option<MainCheckoutStatus> {
    let recorded = load_state(store)?;
    if recorded.reason == Some(SyncReason::Detached) {
        // Someone may have put the checkout back on a branch since: look, so
        // the warning ends with its cause instead of at the next attempt.
        let _span = crate::phase_telemetry::span("main_checkout_state_refresh");
        let branch = GitRepo::discover(main_root)
            .ok()
            .and_then(|checkout| checkout.current_branch().ok())
            .filter(|branch| branch != "HEAD");
        if branch.is_none() {
            return Some(recorded);
        }
        let fresh = MainCheckoutStatus {
            branch,
            reason: None,
            detail: None,
            next_command: None,
            last_result: None,
            ..recorded
        };
        save_state(store, &fresh);
        return Some(fresh);
    }
    // An attempt that held before it read HEAD recorded none: nothing to
    // compare, so the record stands.
    let Some(recorded_head) = recorded.head.clone() else {
        return Some(recorded);
    };
    // An unresolved move marker is reported by its own advice; never read
    // past it as `current`.
    if marker_path(main_root).exists() {
        return Some(recorded);
    }
    let _span = crate::phase_telemetry::span("main_checkout_state_refresh");
    let Ok(checkout) = GitRepo::discover(main_root) else {
        return Some(recorded);
    };
    let Ok(actual) = checkout.head_commit() else {
        return Some(recorded);
    };
    if actual == recorded_head {
        return Some(recorded);
    }
    let mut fresh = recorded;
    fresh.head = Some(actual.clone());
    if let Ok(branch) = checkout.current_branch()
        && branch != "HEAD"
    {
        fresh.branch = Some(branch);
    }
    if let Some((upstream_ref, upstream_head)) = checkout.tracking_upstream() {
        fresh.upstream_ref = Some(upstream_ref);
        fresh.behind = checkout.commit_count_between(&actual, &upstream_head).ok();
        fresh.ahead = checkout.commit_count_between(&upstream_head, &actual).ok();
        fresh.upstream_head = Some(upstream_head.clone());
        if actual == upstream_head {
            fresh.behind = Some(0);
            fresh.ahead = Some(0);
            fresh.last_result = Some("current".into());
            fresh.reason = None;
            fresh.detail = None;
            fresh.next_command = None;
            fresh.blocking_paths.clear();
            fresh.blocking_paths_omitted = 0;
            fresh.blocking_session_id = None;
            fresh.last_sync_at = Some(now_ms);
            fresh.behind_since = None;
        } else if fresh.behind.unwrap_or(0) > 0 {
            fresh.behind_since.get_or_insert(now_ms);
        }
    }
    crate::phase_telemetry::add("main_checkout_state_refreshed", Duration::ZERO);
    save_state(store, &fresh);
    Some(fresh)
}

pub(super) fn save_state(store: &crate::BrokerStore, state: &MainCheckoutStatus) {
    let saved = serde_json::to_string(state)
        .map_err(|error| error.to_string())
        .and_then(|text| {
            store
                .meta_set(STATE_META_KEY, &text)
                .map_err(|error| error.to_string())
        });
    crate::warn_unrecorded("record the main-checkout sync state", saved);
}
