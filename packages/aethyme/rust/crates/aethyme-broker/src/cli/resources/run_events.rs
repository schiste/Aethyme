//! Events and timings of a resource run.

use super::*;

// Progress is advisory: a disconnected caller must not terminate the
// supervisor while its child still owns resources.
pub(super) fn write_resource_run_event(
    mut writer: impl std::io::Write,
    json: bool,
    request_id: &str,
    message: &str,
) {
    let result = if json {
        writeln!(
            writer,
            "{}",
            serde_json::json!({
                "type": "resource_run_event",
                "request_id": request_id,
                "message": message,
            })
        )
    } else {
        writeln!(writer, "resource run: {message}")
    };
    // Progress is best-effort; the supervisor must keep protecting its child.
    result.unwrap_or(());
}

pub(super) fn record_resource_run_phase(
    phase_timings_ms: &mut std::collections::BTreeMap<String, u128>,
    phase: &'static str,
    duration_ms: u128,
) {
    phase_timings_ms.insert(phase.to_string(), duration_ms);
    super::super::telemetry::set_command_metric_details(serde_json::json!({
        "phase_timings_ms": phase_timings_ms,
    }));
}

#[derive(serde::Serialize)]
struct TimedResourceRunReport<'a> {
    #[serde(flatten)]
    pub(super) report: &'a crate::HostResourceRunReport,
    pub(super) phase_timings_ms: &'a std::collections::BTreeMap<String, u128>,
}

pub(super) fn serialize_timed_resource_run_report(
    report: &crate::HostResourceRunReport,
    phase_timings_ms: &std::collections::BTreeMap<String, u128>,
) -> Result<String, serde_json::Error> {
    serde_json::to_string(&TimedResourceRunReport {
        report,
        phase_timings_ms,
    })
}

pub(super) fn format_phase_timings_ms(
    phase_timings_ms: &std::collections::BTreeMap<String, u128>,
) -> String {
    phase_timings_ms
        .iter()
        .map(|(phase, duration_ms)| format!("{phase}={duration_ms}"))
        .collect::<Vec<_>>()
        .join(" ")
}
