use super::*;

/// Keep complete questions intact. Only ambiguous prompts need lease context.
pub(super) fn intent(broker: &Broker, session: &Session, event: &Value) -> String {
    terms(
        event["prompt"].as_str().unwrap_or_default(),
        session.task.as_deref().unwrap_or_default(),
        || {
            broker
                .store_ref()
                .knowledge_scope_paths(session.id, crate::clock::epoch_ms())
                .unwrap_or_default()
        },
    )
}

fn terms(prompt: &str, task: &str, paths: impl FnOnce() -> Vec<String>) -> String {
    if let Some(request) = aethyme_engine::explore::knowledge::focused_prompt(prompt) {
        return request;
    }
    let paths = paths();
    let mut words = paths
        .iter()
        .filter(|p| p.len() <= 96 && !p.contains(char::is_whitespace))
        .take(3)
        .cloned()
        .collect::<Vec<_>>();
    let max = 16 - words.len();
    let prompt_budget = if task.trim().is_empty() { max } else { max - 5 };
    // Retain full paths while bounding even unusually long pasted words.
    let budget = (500 - 15 - words.iter().map(String::len).sum::<usize>()) / max;
    let short = |word: &str| word.chars().take(budget).collect::<String>();
    words.extend(prompt.split_whitespace().take(prompt_budget).map(short));
    let remaining = 16 - words.len();
    words.extend(task.split_whitespace().take(remaining).map(short));
    words.join(" ")
}

/// A selected view is not proof of receipt. Join with hook_delivery for
/// actual stdout success. No content, hashes, labels, paths or prompts.
pub(super) fn measure(state: &Value, view: &Value, changed: bool) {
    if std::env::var("AETHYME_KNOWLEDGE_M0").as_deref() != Ok("1") {
        return;
    }
    let mut event = sample(state, view, changed);
    if let Some(stages) = aethyme_engine::knowledge_service::evidence::take() {
        event["ranking"] = stages;
    }
    if let Some(rows) = view["untrusted_evidence"].as_array() {
        event["projection"] = aethyme_engine::knowledge_service::evidence::projection(rows);
    }
    crate::phase_telemetry::attach("knowledge_delivery", event);
}

pub(super) fn sample(state: &Value, view: &Value, changed: bool) -> Value {
    let status = match view["status"].as_str() {
        Some("verify_revision") => "verify_revision",
        Some("missing") => "missing",
        Some("branch_changed") => "branch_changed",
        _ => "unavailable",
    };
    json!({"schema_version":1,"status":status,
        "mode":if !changed{"unchanged"}else if view["mode"]=="replace"{"replace"}else{"append"},
        "selected":state["rows"].as_array().map(Vec::len),
        "selected_bytes":view["selected_bytes"].as_u64(),
        "included":view["untrusted_evidence"].as_array().map(Vec::len),
        "included_bytes":view["bytes"].as_u64(),
        "omitted":view["omitted"].as_u64()})
}

#[cfg(test)]
mod tests;
