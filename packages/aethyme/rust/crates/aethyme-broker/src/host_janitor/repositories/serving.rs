//! Serving one repository.

use super::*;

/// Give each due repository its turn until `deadline`, one at a time. `stop`
/// is asked before every child: the janitor lock was lost, or host memory is
/// critical and another process would make it worse.
pub fn serve(
    due: &[PathBuf],
    dry_run: bool,
    deadline: Instant,
    stop: &mut dyn FnMut() -> bool,
    run: &mut Runner<'_>,
) -> Vec<RepositoryReport> {
    let _span = crate::phase_telemetry::span("host_janitor_repositories");
    let mut reports = Vec::new();
    for repository in due {
        let mut report = RepositoryReport {
            repository: repository.clone(),
            sweep: "would_run".into(),
            drain: None,
            elapsed_ms: 0,
        };
        if !dry_run {
            let left = deadline.saturating_duration_since(Instant::now());
            if left < CHILD_MINIMUM || stop() {
                break;
            }
            let started = Instant::now();
            report.sweep = run(
                repository,
                &["broker", "gc", "sweep", "--json"],
                CHILD_TIMEOUT.min(left),
            );
            let left = deadline.saturating_duration_since(Instant::now());
            // The sweep only confirms trash. Its deleter starts with ordinary
            // broker commands, which a quiet repository never runs.
            if report.sweep == "ok" && left >= CHILD_MINIMUM && !stop() {
                report.drain = Some(run(
                    repository,
                    &[
                        "broker",
                        "gc",
                        "trash",
                        "drain",
                        "--max-minutes",
                        "4",
                        "--json",
                    ],
                    CHILD_TIMEOUT.min(left),
                ));
            }
            report.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        }
        reports.push(report);
    }
    reports
}
