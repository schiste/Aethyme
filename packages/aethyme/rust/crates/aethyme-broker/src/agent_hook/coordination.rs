//! A session's own actions and the repository's information.

use super::*;

pub(crate) struct SessionCoordination {
    pub(crate) actions: Vec<crate::Blocker>,
    pub(crate) waiters: Vec<crate::CurrentWaiter>,
    pub(crate) information: serde_json::Value,
}

/// Only session-owned recovery goes in the action list. Unscoped observations
/// remain informational here; the broker checks their exact target when an
/// operation is attempted.
pub(crate) fn session_coordination(
    broker: &Broker,
    session_id: Option<i64>,
) -> SessionCoordination {
    let report = broker.collect_blockers_with_recovery(false);
    let (mut actions, other): (Vec<_>, Vec<_>) = report
        .blockers
        .into_iter()
        .partition(|blocker| session_id.is_some() && blocker.session_id == session_id);
    // Another session's own blocker is not this agent's to act on.
    let other: Vec<_> = other
        .into_iter()
        .filter(|blocker| blocker.scope != crate::BlockerScope::Session)
        .collect();
    if let Some(session_id) = session_id {
        let _span = crate::phase_telemetry::span("coordination_action_notice");
        if let Ok(Some(notice)) = broker.session_action_required_blocker(session_id) {
            actions.insert(0, notice);
        }
    }
    let mut warnings_by_kind = std::collections::BTreeMap::new();
    for warning in &other {
        *warnings_by_kind.entry(warning.kind.as_str()).or_insert(0) += 1;
    }
    let fenced = {
        let _span = crate::phase_telemetry::span("coordination_collaboration_fence");
        broker
            .collaboration_fence_state(crate::broker::FenceTrigger::Open)
            .is_some()
    };
    if fenced {
        warnings_by_kind.insert("collaboration_fence", 1);
    }
    let stale = {
        let _span = crate::phase_telemetry::span("coordination_stale_count");
        broker
            .store_ref()
            .recorded_stale_session_count(session_id)
            .ok()
    };
    // A primary checkout that is held and far behind (advice
    // `main-checkout.behind` at severity `blocked`) reaches agents here, not
    // only `status`.
    let main_checkout_stuck = {
        let _span = crate::phase_telemetry::span("coordination_main_checkout_stuck");
        crate::main_checkout_sync::stuck_notice(broker.store_ref(), broker.main_root(), now_ms())
    };
    if main_checkout_stuck.is_some() {
        warnings_by_kind.insert("main_checkout_stuck", 1);
    }
    let mut information = serde_json::json!({
        "count": warnings_by_kind.values().sum::<usize>(),
        "warnings_by_kind": warnings_by_kind,
        "recorded_stale_sessions": stale,
        "unavailable_source_count": report.unavailable.len(),
        "recovery_checks": "not_inspected",
    });
    if let Some(stuck) = main_checkout_stuck {
        information["main_checkout_stuck"] = stuck;
    }
    let waiters = session_id.map_or_else(Vec::new, |id| {
        let _span = crate::phase_telemetry::span("coordination_waiters");
        crate::waiters::current_session_waiters(broker.main_root(), now_ms(), id)
            .into_iter()
            .filter(|waiter| waiter.alive)
            .collect()
    });
    SessionCoordination {
        actions,
        waiters,
        information,
    }
}

pub(crate) fn render_repository_information(view: &serde_json::Value) -> Option<String> {
    let warnings = view["count"].as_u64().unwrap_or(0);
    let unavailable = view["unavailable_source_count"].as_u64().unwrap_or(0);
    let stale = view["recorded_stale_sessions"].as_u64();
    if warnings == 0 && unavailable == 0 && stale == Some(0) {
        return None;
    }
    let stale = stale.map_or_else(|| "unknown".to_string(), |count| count.to_string());
    let mut text = format!(
        "Repository information: {stale} recorded stale session(s), {warnings} other coordination warning(s), {unavailable} unavailable warning source(s)."
    );
    if let Some(reason) = view["main_checkout_stuck"]["reason"].as_str() {
        text.push_str(&format!(
            " BLOCKED: the main checkout is stuck ({reason}) and no longer follows its default branch, so reading it shows stale code; read in your session worktree, and ask the owner to run the recovery commands in `aethyme broker status --json` (advice main-checkout.behind)."
        ));
    }
    Some(text)
}
