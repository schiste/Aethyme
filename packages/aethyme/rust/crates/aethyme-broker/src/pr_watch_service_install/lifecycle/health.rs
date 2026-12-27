//! What the installed service reports about itself.

use super::*;

pub(super) fn health(
    root: &Path,
    uid: u32,
    generation: Option<&str>,
    interval: u64,
    now_ms: u64,
) -> Value {
    let observed = checked_file(&root.join("health.json"), uid)
        .ok()
        .filter(|b| b.len() <= 4096)
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let Some(value) = observed else {
        return json!({"state":"unavailable"});
    };
    let stamp = value.get("finished_unix_ms").and_then(Value::as_u64);
    let bound = generation.is_some_and(hex)
        && value.get("generation").and_then(Value::as_str) == generation
        && value.get("identity").and_then(Value::as_str) == Some("verified")
        && value.get("schema").and_then(Value::as_str) == Some("aethyme.pr-monitor-health/v1");
    let state = if !bound {
        "unbound"
    } else if stamp.is_some_and(|s| s <= now_ms && now_ms - s <= (interval + 120) * 1000) {
        "bound_recent"
    } else {
        "bound_stale_or_clock_unknown"
    };
    // These are observations, never a readiness or notification-delivery claim.
    let allowed = |key: &str, choices: &[&str]| -> Option<String> {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| choices.contains(s))
            .map(str::to_owned)
    };
    json!({"state":state,"finished_unix_ms":stamp,
        "tick":allowed("tick", &["completed","failed","unknown"]),
        "outbox":allowed("outbox", &["empty","pending","unknown"]),
        "delivery":allowed("delivery", &["attempted","not_started"]),"delivery_proven":false})
}
