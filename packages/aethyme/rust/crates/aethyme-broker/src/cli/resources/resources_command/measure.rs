//! `resources measure`: one command's cost, next to its last run.

use super::*;
use crate::command_costs::words::{memory, time};
use crate::command_costs::{Measurement, history, keep, measure};

pub(super) fn resources_measure(parsed: &Parsed) -> Result<(), UsageError> {
    let label = parsed.labels.first().map(String::as_str);
    if parsed.exec_command.is_empty() {
        return list(parsed, label);
    }
    if parsed.json {
        return Err(UsageError::Message(
            "the command's own output is on stdout: measure it first, then read the result with \
             resources measure --json"
                .into(),
        ));
    }
    let measured = {
        let _span = crate::phase_telemetry::span("measured_command");
        measure(&parsed.exec_command, label)
            .map_err(|error| UsageError::Message(format!("could not run the command: {error}")))?
    };
    let now = &measured.measurement;
    // A failed run stops early, so it says nothing about the cost.
    let before = history(Some(&now.label))
        .into_iter()
        .rfind(|run| run.exit_code == 0);
    crate::warn_unrecorded("keep the measurement", keep(now));
    for line in describe(now, before.as_ref()) {
        eprintln!("{line}");
    }
    if measured.status.success() {
        return Ok(());
    }
    // As a shell reports it: 128 and up for a signal.
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&measured.status);
    #[cfg(not(unix))]
    let signal: Option<i32> = None;
    let code = measured.status.code().or(signal.map(|signal| 128 + signal));
    Err(UsageError::SilentExit(
        code.and_then(|code| u8::try_from(code).ok()).unwrap_or(1),
    ))
}

/// The report of `now`, compared with `before`.
pub(super) fn describe(now: &Measurement, before: Option<&Measurement>) -> Vec<String> {
    let compared = |value: u64, old: Option<u64>, show: fn(u64) -> String| match old {
        Some(old) if old > 0 && now.exit_code == 0 => {
            let change = (value as f64 / old as f64 - 1.0) * 100.0;
            format!("{} (before: {}, {change:+.0}%)", show(value), show(old))
        }
        _ => show(value),
    };
    let mut lines = vec![format!("Aethyme measured `{}`:", now.label)];
    lines.push(format!(
        "  Time            {}",
        compared(now.wall_ms, before.map(|run| run.wall_ms), time)
    ));
    lines.push(format!(
        "  Processor time  {}",
        compared(now.cpu_ms, before.map(|run| run.cpu_ms), time)
    ));
    if let Some(peak) = now.peak_mib {
        lines.push(format!(
            "  Peak memory     {}",
            compared(peak, before.and_then(|run| run.peak_mib), memory)
        ));
    }
    if let Some(largest) = &now.largest {
        lines.push(format!(
            "  Largest         {largest}, of up to {} processes",
            now.processes
        ));
    }
    for phase in &now.phases {
        let peak = phase
            .peak_mib
            .map_or_else(String::new, |mib| format!(", {}", memory(mib)));
        lines.push(format!(
            "  Phase {}: {}{peak}",
            phase.name,
            time(phase.wall_ms)
        ));
    }
    lines.push(match (now.exit_code, before) {
        (0, Some(_)) => "  One run each: repeat before trusting a small difference.".into(),
        (0, None) => "  Run it again with the same label after a change to compare.".into(),
        (code, _) => format!("  It failed ({code}), so it is not used for comparisons."),
    });
    lines
}

fn list(parsed: &Parsed, label: Option<&str>) -> Result<(), UsageError> {
    let mut rows = history(label);
    let limit = parsed.limit.and_then(|limit| usize::try_from(limit).ok());
    let hidden = rows.len().saturating_sub(limit.unwrap_or(20));
    rows.drain(..hidden);
    if parsed.json {
        out!("{}", serde_json::json!({ "measurements": rows }));
        return Ok(());
    }
    if rows.is_empty() {
        out!("No measurements here yet: aethyme broker advanced resources measure -- <command>");
        return Ok(());
    }
    out!("Time    Processor time  Peak memory  Exit  Label");
    for row in &rows {
        out!(
            "{:>6}  {:>14}  {:>11}  {:>4}  {}",
            time(row.wall_ms),
            time(row.cpu_ms),
            row.peak_mib.map_or_else(|| "unknown".into(), memory),
            row.exit_code,
            row.label
        );
    }
    Ok(())
}
