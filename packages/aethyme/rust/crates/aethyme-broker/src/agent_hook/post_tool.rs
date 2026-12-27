//! The `PostToolUse` outcome.

use super::*;

fn observe_post_tool(
    main: &std::path::Path,
    store: &BrokerStore,
    session: &Session,
) -> Option<HookOutcome> {
    let own = hook_state_path(main, "hook-own-view", session.id)?;
    let previous = serde_json::from_slice(&std::fs::read(own).ok()?).ok()?;
    if !recent_own_view(&previous, now_ms())
        || !store.unread_session_notes(session.id).ok()?.is_empty()
        || !store.unread_automation_notes(session.id).ok()?.is_empty()
    {
        return None;
    }
    let peers = recorded_peer_view_update(store, main, session.id, false);
    let task = reminder(main, store, session, Moment::Tool);
    Some(append_context(
        append_context(HookOutcome::Silent, task),
        peers,
    ))
}

/// Hand a note from another session to this agent at the first turn
/// boundary after a tool call, instead of waiting for its next prompt or
/// broker command. Silent, and read-only, when nothing is unread.
pub(super) fn on_post_tool_use(cwd: &std::path::Path) -> HookOutcome {
    if let Some((main, store, session)) = registered_hook_session(cwd)
        && let Some(outcome) = observe_post_tool(&main, &store, &session)
    {
        crate::phase_telemetry::add("hook_post_recorded_view", std::time::Duration::ZERO);
        return outcome;
    }
    let Some(mut snapshot) = Broker::open_snapshot(cwd).ok() else {
        return HookOutcome::Silent;
    };
    let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let Some(session) = current_session(&mut snapshot, &canonical) else {
        return HookOutcome::Silent;
    };
    let store = snapshot.store_ref();
    let task = reminder(snapshot.main_root(), store, &session, Moment::Tool);
    let own = [task, own_view_update(&snapshot, &session, false)]
        .into_iter()
        .flatten()
        .reduce(|task, own| format!("{task}\n{own}"));
    let peers = peer_view_update(&snapshot, &session, false);
    let unread = !store
        .unread_session_notes(session.id)
        .unwrap_or_default()
        .is_empty()
        || !store
            .unread_automation_notes(session.id)
            .unwrap_or_default()
            .is_empty();
    if !unread {
        return append_context(append_context(HookOutcome::Silent, own), peers);
    }
    drop(snapshot);
    let Some(mut broker) = Broker::open(cwd).ok() else {
        return append_context(append_context(HookOutcome::Silent, own), peers);
    };
    append_context(
        append_context(deliver_notes(&mut broker, &session), own),
        peers,
    )
}
