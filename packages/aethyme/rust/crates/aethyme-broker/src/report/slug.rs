//! Slugs and gate observations from events.

use super::*;

pub(super) fn title_slug(title: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for character in title.chars() {
        if character.is_ascii_alphanumeric() {
            if separator && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(character.to_ascii_lowercase());
            separator = false;
        } else {
            separator = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "report".into()
    } else {
        slug
    }
}

pub(super) fn gate_observation_from_event(event: &crate::Event) -> Option<(GateRunOutcome, i64)> {
    let payload = serde_json::from_str::<serde_json::Value>(event.payload_json.as_deref()?).ok()?;
    let gate = payload.get("gate")?.as_str()?.to_string();
    let tree_hash = payload.get("tree")?.as_str()?.to_string();
    let cached = event.kind == crate::events::GATE_CACHED;
    let status = if cached {
        crate::GateStatus::parse(payload.get("cached_status")?.as_str()?).ok()?
    } else {
        crate::GateStatus::parse(event.kind.strip_prefix("gate.")?).ok()?
    };
    let failure_class = payload
        .get("failure_class")
        .and_then(serde_json::Value::as_str)
        .map(crate::GateFailureClass::parse)
        .transpose()
        .ok()?;
    Some((
        GateRunOutcome {
            gate,
            run_id: payload.get("run_id").and_then(serde_json::Value::as_i64),
            tree_hash,
            definition_hash: String::new(),
            cache_provenance: payload
                .get("cache_provenance")
                .cloned()
                .and_then(|value| serde_json::from_value(value).ok()),
            resource_lease: None,
            managed_cache: None,
            broker_database: None,
            wait_duration_ms: None,
            first_output_ms: None,
            output_bytes: None,
            status,
            failure_class,
            cached,
            exit_code: None,
            duration_ms: payload.get("saved_ms").and_then(serde_json::Value::as_i64),
            log_path: None,
            environment: crate::GateEnvironment::default(),
            host_fault: false,
            environment_text_test_failure: false,
        },
        event.ts,
    ))
}
