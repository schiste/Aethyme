//! Event payloads derived from generated artifacts.

use super::*;

/// Compact payload from generated onboarding and Act artifacts.
pub fn event_payload_from_generated_artifacts(repo_path: &Path) -> Result<Value, String> {
    let repo_path = resolve_path(repo_path);
    let onboarding_path = repo_path.join(ONBOARDING_JSON_PATH);
    let act_path = repo_path.join(ACT_STARTER_JSON_PATH);
    let mut payload = Value::object();
    if onboarding_path.exists() {
        let text = std::fs::read_to_string(&onboarding_path)
            .map_err(|e| format!("{}: {e}", onboarding_path.display()))?;
        let onboarding =
            pyjson::loads(&text).map_err(|e| format!("{}: {e}", onboarding_path.display()))?;
        payload.set("onboarding", onboarding_summary_payload(&onboarding)?);
    }
    if act_path.exists() {
        let text = std::fs::read_to_string(&act_path)
            .map_err(|e| format!("{}: {e}", act_path.display()))?;
        let act = pyjson::loads(&text).map_err(|e| format!("{}: {e}", act_path.display()))?;
        payload.set("act", act_summary_payload(&act)?);
    }
    Ok(payload)
}

/// The onboarding summary block shared by deploy events and `summarize`.
pub fn onboarding_summary_payload(onboarding: &Value) -> Result<Value, String> {
    validate_onboarding_schema(onboarding)?;
    let telemetry = req(onboarding, "telemetry")?;
    let counts = req(telemetry, "counts")?;
    Ok(obj(vec![
        ("commands", req(counts, "commands")?.clone()),
        ("areas", req(counts, "areas")?.clone()),
        ("entrypoints", req(counts, "entrypoints")?.clone()),
        ("notes", req(counts, "notes")?.clone()),
        (
            "overrides_applied",
            req(telemetry, "overrides_applied")?.clone(),
        ),
        (
            "override_invalid",
            req(telemetry, "override_invalid")?.clone(),
        ),
    ]))
}

/// The act summary block shared by deploy events and `summarize`.
pub fn act_summary_payload(act: &Value) -> Result<Value, String> {
    let commands = req(act, "commands")?;
    let telemetry = req(act, "telemetry")?;
    Ok(obj(vec![
        (
            "has_fast_test",
            Value::Bool(
                commands
                    .get("fast_test")
                    .map(Value::truthy)
                    .unwrap_or(false),
            ),
        ),
        ("entrypoints", req(telemetry, "entrypoint_count")?.clone()),
        (
            "caution_zones",
            req(telemetry, "caution_zone_count")?.clone(),
        ),
    ]))
}
