//! Command totals per release.

use super::*;

/// Nearest-rank percentile of an ascending slice; 0 when empty.
pub(super) fn percentile(sorted: &[u64], percent: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (sorted.len() * percent).div_ceil(100).max(1);
    sorted[rank - 1]
}

/// Fold metric rows into one entry per release, oldest first activity first.
/// Lines that are not JSON objects are skipped, as every reader of this file
/// does: a torn final line must not hide the rest.
pub fn by_release<'a>(lines: impl Iterator<Item = &'a str>) -> serde_json::Value {
    summarize(lines, |_| {})
}

/// Share a single JSON parse with the all-release output and byte totals.
pub(crate) fn summarize<'a>(
    lines: impl Iterator<Item = &'a str>,
    observe: impl FnMut(&serde_json::Map<String, serde_json::Value>),
) -> serde_json::Value {
    summarize_rows(
        lines.filter_map(|line| serde_json::from_str(line).ok()),
        observe,
    )
}

pub(super) fn release_json(version: &str, release: ReleaseTotals) -> serde_json::Value {
    let mut calls = 0u64;
    let mut total_ms = 0u64;
    let mut not_ok = 0u64;
    let commands: Vec<serde_json::Value> = release
        .commands
        .into_iter()
        .map(|(command, mut totals)| {
            totals.durations_ms.sort_unstable();
            let count = totals.durations_ms.len() as u64;
            let sum: u64 = totals.durations_ms.iter().sum();
            let ok = totals.exit_classes.get("ok").copied().unwrap_or(0);
            calls += count;
            total_ms += sum;
            not_ok += count - ok;
            // The five phases that cost most, so a regression names where.
            let mut phases: Vec<(String, u64)> = totals.phase_ms.into_iter().collect();
            phases.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            phases.truncate(5);
            serde_json::json!({
                "command": command,
                "calls": count,
                "total_ms": sum,
                "p50_ms": percentile(&totals.durations_ms, 50),
                "p90_ms": percentile(&totals.durations_ms, 90),
                "p95_ms": percentile(&totals.durations_ms, 95),
                "not_ok": count - ok,
                "exit_classes": totals.exit_classes,
                "top_phases_ms": phases
                    .into_iter()
                    .map(|(phase, ms)| serde_json::json!({"phase": phase, "total_ms": ms}))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::json!({
        "aethyme_version": version,
        "first_ts": release.first_ts,
        "last_ts": release.last_ts,
        "calls": calls,
        "total_ms": total_ms,
        "not_ok": not_ok,
        "delivery": release.sessions.report(),
        "commands": commands,
    })
}
