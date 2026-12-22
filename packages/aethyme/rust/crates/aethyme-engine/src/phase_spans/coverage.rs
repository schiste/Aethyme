//! Local M0 coverage. Only fixed labels and numeric aggregates leave this module.
mod contract;
use serde_json::{Value, json};

pub fn enabled() -> bool {
    std::env::var_os("AETHYME_KNOWLEDGE_M0").as_deref() == Some(std::ffi::OsStr::new("1"))
}

pub fn sample(
    command: &str,
    outcome: &str,
    reason: &str,
    ms: u64,
    measured: bool,
    open: usize,
) -> Value {
    let terminal = contract::terminal(outcome, reason);
    let counts = contract::counts(ms, terminal, measured, open);
    json!({
        "schema_version":1,
        "surface":contract::surface(command),
        "terminal":terminal,
        "duration_ms":ms,
        "expected":counts.expected,
        "observed":counts.observed,
        "open":counts.open,
    })
}

pub fn command(
    command: &str,
    outcome: &str,
    ms: u64,
    details: &serde_json::Map<String, Value>,
) -> Value {
    let interrupted = details
        .get("interrupted")
        .and_then(|v| v.get("open_spans"))
        .and_then(Value::as_array);
    let open = interrupted.map_or(0, Vec::len);
    let reason = details
        .get("outcome_reason")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let measured = details
        .get("phase_timings_ms")
        .and_then(Value::as_object)
        .is_some_and(|phases| {
            phases.iter().any(|(name, time)| {
                name != "engine_metric_enrollment"
                    && time.as_u64().is_some_and(|v| v > 0)
                    && !interrupted.is_some_and(|names| {
                        names.iter().any(|s| s.as_str() == Some(name.as_str()))
                    })
            })
        });
    sample(command, outcome, reason, ms, measured, open)
}

#[cfg(test)]
#[test]
fn projection_keeps_interrupted_names_local_and_tolerates_malformed_details() {
    let details = json!({"phase_timings_ms":{"/private/path":10,"engine_metric_enrollment":20},
        "interrupted":{"open_spans":["/private/path"]}});
    let record = command("explore", "interrupted", 20, details.as_object().unwrap());
    assert_eq!(record["open"], 1);
    assert_eq!(record["observed"], 2);
    assert!(!record.to_string().contains("private"));
    for (timing, observed) in [(json!(null), 2), (json!({"work":15}), 4)] {
        let details = json!({"phase_timings_ms":timing});
        assert_eq!(
            command("status", "succeeded", 20, details.as_object().unwrap())["observed"],
            observed
        );
    }
}
