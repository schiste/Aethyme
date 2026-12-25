//! Running the tools' own clean-up steps.

use super::*;

/// Run (or, dry, list) `steps` within `deadline`.
pub fn run_steps(
    steps: &[ToolStep],
    path: &[PathBuf],
    dry_run: bool,
    deadline: Instant,
    free: &mut dyn FnMut() -> Option<u64>,
    runner: &mut Runner<'_>,
) -> Vec<ToolReport> {
    let _span = crate::phase_telemetry::span("host_janitor_tool_gc");
    let mut reports = Vec::new();
    for step in steps {
        let mut report = ToolReport {
            step: step.name.to_string(),
            outcome: String::new(),
            exit_code: None,
            elapsed_ms: 0,
            free_gained_bytes: None,
        };
        let Some(program) = resolve(step.program, path) else {
            report.outcome = "not_installed".into();
            reports.push(report);
            continue;
        };
        if dry_run {
            report.outcome = "would_run".into();
            reports.push(report);
            continue;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left < Duration::from_secs(5) {
            report.outcome = "skipped_budget".into();
            reports.push(report);
            continue;
        }
        let before = free();
        let started = Instant::now();
        let outcome = runner(&program, step.args, step.timeout.min(left));
        report.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if let Some(code) = outcome.strip_prefix("failed:") {
            report.exit_code = code.parse().ok();
            report.outcome = "failed".into();
        } else {
            report.outcome = outcome;
        }
        report.free_gained_bytes = match (before, free()) {
            (Some(before), Some(after)) => Some(after.saturating_sub(before)),
            _ => None,
        };
        reports.push(report);
    }
    reports
}
