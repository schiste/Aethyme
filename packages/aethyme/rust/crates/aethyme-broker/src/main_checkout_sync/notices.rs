//! The stuck notice and the reminder at session start.

use super::*;

/// What the agent hook tells an agent when the primary checkout is stuck
/// (advice `main-checkout.behind` at severity `blocked`): the hold reason and
/// where the recovery commands are. Stable text, so it is delivered once and
/// again only when the reason changes.
pub(crate) fn stuck_notice(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Option<serde_json::Value> {
    let state = load_current_state(store, main_root, now_ms)?;
    let (config, _) = load_config(main_root);
    stuck_verdict(&state, &config, now_ms)?;
    if state_detached_by_jj(&state, main_root) {
        return None;
    }
    Some(serde_json::json!({
        "advice": ADVICE_ID,
        "reason": state.reason.map_or("held", SyncReason::as_str),
    }))
}

/// The one line `broker start` prints when the primary checkout left its
/// branch, or is behind by more than the threshold. Measures the commit count fresh (start has just
/// fetched the default branch); the time since the last sync comes from the
/// recorded state.
pub(crate) fn start_reminder(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Option<String> {
    let checkout = GitRepo::discover(main_root).ok()?;
    let state = load_state(store).unwrap_or_default();
    if state.last_sync_at.is_some()
        && checkout.current_branch().is_ok_and(|name| name == "HEAD")
        && !detached_by_jj(&checkout)
    {
        let (operation, command) = left_branch_recovery(main_root);
        let restore = command
            .map(|command| format!(", who can restore it with `{command}`"))
            .unwrap_or_default();
        return Some(format!(
            "warning: the main checkout {} is on no branch (detached){operation}, so it no longer follows its default branch; work in your session worktree, and tell the owner{restore} (details: aethyme broker status --full --json)",
            main_root.display(),
        ));
    }
    let (upstream, upstream_commit) = checkout.upstream_default()?;
    let head = checkout.head_commit().ok()?;
    if head == upstream_commit {
        return None;
    }
    let behind = checkout
        .commit_count_between(&head, &upstream_commit)
        .ok()?;
    let (config, _) = load_config(main_root);
    let mut probe = state.clone();
    probe.reason = None;
    probe.behind = Some(behind);
    probe.fetch_failures = 0;
    behind_verdict(&probe, &config, now_ms)?;
    Some(format!(
        "note: the main checkout {} is {behind} commit(s) behind {upstream}{}; read code in your session worktree, not the main checkout (details: aethyme broker status --full --json)",
        main_root.display(),
        state
            .last_sync_at
            .map(|at| format!(" (last synced {} ago)", human_age(now_ms - at)))
            .unwrap_or_default()
    ))
}
