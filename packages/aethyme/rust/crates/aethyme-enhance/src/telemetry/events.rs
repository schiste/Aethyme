//! The append-only experience event log and its summaries.

use super::*;

/// Append one telemetry event to the repo-local ledger.
pub fn append_event(repo_path: &Path, event_type: &str, payload: Value) -> Result<(), String> {
    let repo_path = resolve_path(repo_path);
    let log_path = repo_path.join(TELEMETRY_LOG_PATH);
    ensure_no_symlink_in_path(&repo_path, &log_path)?;
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let event = obj(vec![
        (
            "schema_version",
            Value::str("aethyme-experience-telemetry-v1"),
        ),
        ("event_type", Value::str(event_type)),
        ("timestamp", Value::str(now_iso_utc())),
        ("repo_path", Value::str(repo_path.display().to_string())),
        ("payload", payload),
    ]);
    let line = format!("{}\n", pyjson::dumps_compact(&event));
    use std::io::Write;
    let mut handle = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&log_path)
        .map_err(|e| format!("{}: {e}", log_path.display()))?;
    handle
        .write_all(line.as_bytes())
        .map_err(|e| format!("{}: {e}", log_path.display()))
}

/// Summarize repo-local experience telemetry.
pub fn summarize_events(repo_path: &Path) -> Result<Value, String> {
    let repo_path = resolve_path(repo_path);
    let log_path = repo_path.join(TELEMETRY_LOG_PATH);
    if !log_path.exists() {
        return Ok(obj(vec![
            ("exists", Value::Bool(false)),
            ("path", Value::str(TELEMETRY_LOG_PATH)),
            ("event_count", Value::Int(0)),
            ("by_type", Value::object()),
            ("last_event_type", Value::Null),
        ]));
    }
    let text =
        std::fs::read_to_string(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
    let mut counts = Value::object();
    let mut last_event_type: Option<String> = None;
    let mut total: i128 = 0;
    for line in py_splitlines(&text) {
        if line.trim().is_empty() {
            continue;
        }
        total += 1;
        let Ok(event) = pyjson::loads(line) else {
            let current = counts
                .get("invalid_json")
                .and_then(|v| match v {
                    Value::Int(n) => Some(*n),
                    _ => None,
                })
                .unwrap_or(0);
            counts.set("invalid_json", Value::Int(current + 1));
            last_event_type = Some("invalid_json".to_string());
            continue;
        };
        let event_type = match event.get("event_type") {
            Some(v) if v.truthy() => v.py_str(),
            _ => "unknown".to_string(),
        };
        let current = counts
            .get(&event_type)
            .and_then(|v| match v {
                Value::Int(n) => Some(*n),
                _ => None,
            })
            .unwrap_or(0);
        counts.set(&event_type, Value::Int(current + 1));
        last_event_type = Some(event_type);
    }
    Ok(obj(vec![
        ("exists", Value::Bool(true)),
        ("path", Value::str(TELEMETRY_LOG_PATH)),
        ("event_count", Value::Int(total)),
        ("by_type", counts),
        (
            "last_event_type",
            last_event_type.map(Value::Str).unwrap_or(Value::Null),
        ),
    ]))
}

/// Detailed repo-local telemetry report.
pub fn detailed_report(repo_path: &Path) -> Result<Value, String> {
    let repo_path = resolve_path(repo_path);
    let log_path = repo_path.join(TELEMETRY_LOG_PATH);
    let summary = summarize_events(&repo_path)?;
    #[cfg(test)]
    projections::FRESHNESS_CHECKS.with(|count| count.set(count.get() + 1));
    let freshness = override_freshness(&repo_path);
    if !log_path.exists() {
        let kpis = derive_kpis(
            &Value::object(),
            &Value::object(),
            &Value::object(),
            &freshness,
        );
        let mut report = summary;
        report.set("recent_events", Value::Array(vec![]));
        report.set("wrapper_invocations", Value::object());
        report.set("latest_payloads", Value::object());
        report.set("freshness", freshness);
        report.set("kpis", kpis);
        return Ok(report);
    }

    let text =
        std::fs::read_to_string(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
    let mut recent_events: Vec<Value> = Vec::new();
    let mut wrapper_invocations = Value::object();
    let mut latest_payloads = Value::object();

    for line in py_splitlines(&text) {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(event) = pyjson::loads(line) else {
            continue;
        };
        let event_type = match event.get("event_type") {
            Some(v) if v.truthy() => v.py_str(),
            _ => "unknown".to_string(),
        };
        let payload = match event.get("payload") {
            Some(v) if v.truthy() => v.clone(),
            _ => Value::object(),
        };
        latest_payloads.set(&event_type, payload.clone());
        if event_type == "wrapper.invocation" {
            let wrapper_name = match payload.get("wrapper_name") {
                Some(v) if v.truthy() => v.py_str(),
                _ => "unknown".to_string(),
            };
            let current = wrapper_invocations
                .get(&wrapper_name)
                .and_then(|v| match v {
                    Value::Int(n) => Some(*n),
                    _ => None,
                })
                .unwrap_or(0);
            wrapper_invocations.set(&wrapper_name, Value::Int(current + 1));
        }
        recent_events.push(obj(vec![
            (
                "timestamp",
                event.get("timestamp").cloned().unwrap_or(Value::Null),
            ),
            ("event_type", Value::str(event_type)),
            ("payload", payload),
        ]));
    }

    let by_type = summary.get("by_type").cloned().unwrap_or(Value::object());
    let kpis = derive_kpis(&latest_payloads, &wrapper_invocations, &by_type, &freshness);
    let recent_tail: Vec<Value> = recent_events.iter().rev().take(10).rev().cloned().collect();
    let mut report = summary;
    report.set("recent_events", Value::Array(recent_tail));
    report.set("wrapper_invocations", wrapper_invocations);
    report.set("latest_payloads", latest_payloads);
    report.set("freshness", freshness);
    report.set("kpis", kpis);
    Ok(report)
}

/// Record that an Aethyme-provided wrapper or hook was invoked.
/// Mirrors Python `record_wrapper_invocation`: `details` is attached
/// only when truthy (a non-empty object).
pub fn record_wrapper_invocation(
    repo_path: &Path,
    wrapper_name: &str,
    details: Option<Value>,
) -> Result<(), String> {
    let mut payload = Value::object();
    payload.set("wrapper_name", Value::str(wrapper_name));
    if let Some(details) = details {
        if details.truthy() {
            payload.set("details", details);
        }
    }
    append_event(repo_path, "wrapper.invocation", payload)
}
