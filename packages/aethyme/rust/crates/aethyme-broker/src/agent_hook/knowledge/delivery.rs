use super::delta::Delta;
use super::*;

/// A start hook asks with the task and up to three leased paths.
pub(super) fn start_words(broker: &Broker, session: &Session) -> String {
    let mut words = broker
        .store_ref()
        .knowledge_scope_paths(session.id, crate::clock::epoch_ms())
        .unwrap_or_default();
    words.retain(|path| path.len() <= 96 && !path.contains(char::is_whitespace));
    words.truncate(3);
    words.extend(session.task.clone());
    words.join(" ")
}

/// Leave out records whose quoted source changed since they were written.
pub(super) fn drop_changed(view: &mut Value) {
    let Some(rows) = view["untrusted_evidence"].as_array_mut() else {
        return;
    };
    rows.retain(|row| row["source_check"] != "changed");
    let bytes = rows.iter().map(|row| row.to_string().len()).sum::<usize>();
    if rows.is_empty() && view["status"] == "verify_revision" {
        view["status"] = json!("missing");
    }
    view["bytes"] = json!(bytes);
}

/// A selected view is not proof of receipt. Join with hook_delivery for
/// actual stdout success. No content, hashes, labels, paths or prompts.
pub(super) fn measure(
    moment: &'static str,
    delta: &Delta,
    view: &Value,
    known: &Value,
    text: Option<&str>,
) {
    if std::env::var("AETHYME_KNOWLEDGE_M0").as_deref() != Ok("1") {
        return;
    }
    let mut event = sample(delta, view, known, text);
    event["moment"] = json!(moment);
    if let Some(stages) = aethyme_engine::knowledge_service::evidence::take() {
        event["ranking"] = stages;
    }
    if let Some(rows) = view["untrusted_evidence"].as_array() {
        event["projection"] = aethyme_engine::knowledge_service::evidence::projection(rows);
    }
    crate::phase_telemetry::attach("knowledge_delivery", event);
}

pub(super) fn sample(delta: &Delta, view: &Value, known: &Value, text: Option<&str>) -> Value {
    let status = match view["status"].as_str() {
        Some("verify_revision") => "verify_revision",
        Some("missing") => "missing",
        Some("branch_changed") => "branch_changed",
        _ => "unavailable",
    };
    let mode = match text {
        None => "unchanged",
        Some(_) if delta.failure.is_some() => "replace",
        Some(_) => "append",
    };
    json!({"schema_version":1,"status":status,"mode":mode,
        "selected":delta.selected,
        "selected_bytes":view["bytes"].as_u64(),
        "included":delta.rows.len(),
        "included_bytes":delta.rows.iter().map(|row| row.to_string().len()).sum::<usize>(),
        "omitted":view["omitted"].as_u64(),
        "delivered_chars":text.map_or(0, |text| text.chars().count()),
        "dropped_weak":known["weak_dropped"].as_u64(),
        "dropped_sent":delta.dropped_sent})
}
