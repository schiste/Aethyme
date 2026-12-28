//! The two ways the session view is printed.

use super::*;

pub(super) fn render_session_json(
    parsed: &Parsed,
    broker: &Broker,
    session_id: i64,
    form: StatusForm,
    reads: SessionReads,
) -> Result<(), UsageError> {
    let SessionReads {
        block,
        scratch_dir: _,
        count,
        records,
        peers,
        coordination,
        main_checkout,
        main_checkout_advice,
        gc_service_advice,
        stack,
    } = reads;
    let mut snapshot = serde_json::json!({
        "schema": "aethyme.broker-session-view/v2",
        "session": block,
        "peer_state": peers,
        "global_state": coordination.information,
        "lease_release_requests": {"count": count, "omitted_count": count.saturating_sub(records.len()), "records": records},
        "data_freshness": {"global_warnings": "recorded_partial", "peer_state": "recorded_only", "ownership_claims": "not_inspected", "session_advice": "partial", "deferred_checks_are_unknown": true},
        "drilldown": {"leases": format!("aethyme broker advanced leases --session {session_id} --json"), "recovery": "aethyme broker unblock", "full_status": "aethyme broker status --full --json"}
    });
    if let Some(state) = &main_checkout {
        snapshot["main_checkout"] = serde_json::to_value(state)?;
    }
    if !main_checkout_advice.is_empty() {
        snapshot["main_checkout_advice"] = serde_json::to_value(&main_checkout_advice)?;
    }
    if let Some(advice) = &gc_service_advice {
        snapshot["gc_service_advice"] = serde_json::to_value([advice])?;
    }
    let mut value = crate::cli::status_revision::render_session(
        snapshot,
        broker.main_root(),
        Some(session_id),
        parsed.status_revision.as_deref(),
    )?;
    value["form"] = serde_json::json!(form.as_str());
    value["hint"] = serde_json::json!(
        "Use the pre-edit decision and this session's next action. Drill down when you need additional evidence."
    );
    // Outside the revisioned sections: always the current stack.
    if let Some(stack) = &stack {
        value["stack"] = stack.clone();
    }
    out!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

pub(super) fn render_session_text(reads: SessionReads) {
    let SessionReads {
        block,
        scratch_dir,
        count,
        records,
        peers,
        coordination,
        main_checkout: _,
        main_checkout_advice,
        gc_service_advice,
        stack,
    } = reads;
    out!(
        "{}",
        crate::cli::status_extras::render_routine_session(&block, true)
    );
    if let Some(path) = &scratch_dir {
        out!("Scratch directory: {}", path.display());
    }
    if let Some(line) = crate::agent_hook::render_peer_information(&peers) {
        out!("{line}");
    }
    if count > 0 {
        out!(
            "Coordination: {count} pending lease release request(s) involving this session (optional heads-ups; no reply needed)."
        );
        for request in records {
            out!(
                "  request {} for {} (session {} → session {})",
                request["request_id"],
                request["path"],
                request["requester_session_id"],
                request["holder_session_id"]
            );
        }
    }
    if let Some(line) = crate::agent_hook::render_repository_information(&coordination.information)
    {
        out!("{line}");
    }
    for advice in &main_checkout_advice {
        out!("Main checkout: {}", advice.summary);
    }
    if let Some(advice) = &gc_service_advice {
        out!("GC service: {}", advice.summary);
    }
    if let Some(action) = stack
        .as_ref()
        .and_then(|stack| stack.get("next_action"))
        .and_then(serde_json::Value::as_str)
    {
        out!("Stack: {action}");
    }
    out!("Details: aethyme broker status --full --json");
}
