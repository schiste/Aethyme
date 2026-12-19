use super::Event;
use serde_json::Value;

pub(super) fn valid(event: &Event) -> bool {
    if !matches!(
        event.kind.as_str(),
        "gate.cached" | crate::events::BROKER_COMMAND_FAILED
    ) {
        return true;
    }
    let Some(value) = event
        .payload_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
    else {
        return false;
    };
    if event.kind == "gate.cached" {
        return value["saved_ms"]
            .as_u64()
            .is_some_and(|n| n <= i64::MAX as u64 / crate::metric_window::ROW_LIMIT as u64);
    }
    value["command_surface"].is_string() && value["exit_code"].is_u64()
}
