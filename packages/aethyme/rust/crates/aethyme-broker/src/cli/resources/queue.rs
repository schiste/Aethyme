//! Queue standing and contention advice.

use super::*;

#[derive(serde::Serialize)]
pub(in super::super) struct ResourceAcquireFailure<'a> {
    pub(super) code: &'a str,
    pub(super) request_id: &'a str,
    pub(super) retryable: bool,
    pub(super) waited_ms: u128,
    pub(super) conflicts: &'a [crate::HostResourceConflict],
    /// Arrival-order standing at refusal; absent when no queue was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) queue: Option<&'a crate::HostResourceQueueReport>,
}

/// Attach the acquisition's queue evidence to the command metric, alongside
/// any phase timings already recorded.
pub(super) fn record_resource_wait_metric(
    stats: Option<&crate::HostResourceWaitStats>,
    phase_timings_ms: Option<&std::collections::BTreeMap<String, u128>>,
) {
    let mut details = serde_json::Map::new();
    if let Some(phase_timings_ms) = phase_timings_ms {
        details.insert(
            "phase_timings_ms".into(),
            serde_json::json!(phase_timings_ms),
        );
    }
    if let Some(stats) = stats {
        details.insert(
            "resource_queue".into(),
            serde_json::json!({
                "waited_ms": stats.waited_ms,
                "attempts": stats.attempts,
                "poll_ticks": stats.poll_ticks,
                "queued": stats.queued,
                "position_at_enqueue": stats.position_at_enqueue,
                "times_skipped": stats.times_skipped,
                "reaped_dead_waiters": stats.reaped_dead_waiters,
            }),
        );
    }
    if !details.is_empty() {
        super::super::telemetry::set_command_metric_details(serde_json::Value::Object(details));
    }
}

pub(super) fn render_queue_report(queue: &crate::HostResourceQueueReport) {
    if queue.resources.is_empty() {
        return;
    }
    out!(
        "  queue: position {}{}, waited {}ms, skipped {} time(s)",
        queue.position,
        if queue.queued { "" } else { " (not queued)" },
        queue.waited_ms,
        queue.times_skipped
    );
    for standing in &queue.resources {
        out!(
            "    {} {} — {} waiter(s) ahead ({} unit(s)), {} behind; {} allocated{}; holders: {}",
            standing.kind,
            standing.resource,
            standing.waiters_ahead,
            standing.units_ahead,
            standing.waiters_behind,
            standing.units_allocated,
            standing
                .limit
                .map_or_else(String::new, |limit| format!("/{limit}")),
            if standing.holders.is_empty() {
                "none".to_string()
            } else {
                standing
                    .holders
                    .iter()
                    .map(|holder| holder.lease_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
    }
}

// Keep this off successful acquisition and retry paths. It is observational
// advice after a final refusal, never a reason to alter admission or ownership.
pub(super) fn contention_advice(
    code: &str,
    capture: impl FnOnce() -> Option<crate::resource_pressure::Report>,
) -> Option<serde_json::Value> {
    if code != "resource_contention" {
        return None;
    }
    let report = capture();
    Some(serde_json::json!({
        "type": "resource_contention_advice",
        "schema": "aethyme.resource-contention-advice/v1",
        "reason": "resource_contention_memory_pressure_unproven",
        "observation": if report.is_some() { "available" } else { "unavailable" },
        "report": report,
        "next_action": "aethyme broker advanced resources pressure --json",
        "cleanup_authorized": false,
    }))
}

pub(super) fn emit_contention_advice(code: &str) {
    if let Some(advice) = contention_advice(code, || {
        // A global host-resource command can run outside a broker repository.
        // Missing state, capture errors and malformed state are not admission
        // errors; preserve the original refusal and emit unknown diagnostics.
        match open_broker(true) {
            Ok(broker) => broker.resource_pressure_report().ok(),
            Err(_) => None,
        }
    }) {
        eprintln!("{advice}");
    }
}
