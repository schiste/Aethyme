//! How a supervised console ends: the refusal, the report and the exit code.

use super::*;

/// Remove the marker of a run that failed and return the refusal to report.
/// `Err` is a failure met while doing that, which takes its place.
pub(super) fn console_run_failure(
    error: crate::HostResourceRunError,
    repository: &str,
    marker_path: Option<&Path>,
) -> Result<UsageError, UsageError> {
    match error {
        // Contention here is the feature, not a fault: in `singular`
        // it means a console is already serving this repository. Say
        // which one instead of reporting a bare resource conflict.
        crate::HostResourceRunError::Resource(crate::HostResourceError::Conflict {
            conflicts,
            ..
        }) => {
            let message = console_already_running(repository, &conflicts)?;
            if let Some(path) = marker_path {
                crate::remove_console_marker(path)?;
            }
            Ok(UsageError::Message(message))
        }
        error => {
            if let Some(path) = marker_path {
                crate::remove_console_marker(path)?;
            }
            Ok(error.into())
        }
    }
}

fn console_already_running(
    repository: &str,
    conflicts: &[crate::HostResourceConflict],
) -> Result<String, UsageError> {
    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
    let running = crate::console_leases(&coordinator.list(false)?, repository);
    let mut message = String::from("a console is already running for this repository");
    for lease in &running {
        message.push_str(&format!(
            "\n  port {} pid {} (aethyme broker advanced console status)",
            crate::console_port(lease).unwrap_or("-"),
            lease
                .holder_pid
                .map_or_else(|| "-".into(), |pid| pid.to_string()),
        ));
    }
    if running.is_empty() {
        for conflict in conflicts {
            message.push_str(&format!(
                "\n  {} {}",
                conflict.resource_key, conflict.reason
            ));
        }
    }
    Ok(message)
}

pub(super) fn finish_console_run(
    report: &crate::HostResourceRunReport,
    records: &ConsoleRunRecords,
    json: bool,
) -> Result<(), UsageError> {
    if let Some(path) = records.marker_path.as_deref() {
        crate::remove_console_marker(path).map_err(|error| {
            UsageError::Message(format!(
                "console stopped but could not remove runtime marker {}: {error}",
                path.display()
            ))
        })?;
    }
    print_console_run_report(report, &records.phase_timings_ms, json)?;
    let exit = if report.child_exit_code != 0 {
        report.child_exit_code
    } else if report.authority_lost || report.final_lease_state != crate::HostLeaseState::Released {
        70
    } else {
        0
    };
    if exit != 0 {
        note_supervised_failure(report);
        return Err(UsageError::SilentExit(exit));
    }
    Ok(())
}

fn print_console_run_report(
    report: &crate::HostResourceRunReport,
    phase_timings_ms: &std::collections::BTreeMap<String, u128>,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        eprintln!(
            "{}",
            serialize_timed_resource_run_report(report, phase_timings_ms)?
        );
    } else {
        eprintln!(
            "console: child={} final={} phases_ms=[{}]",
            report.child_exit_code,
            report.final_lease_state.as_str(),
            format_phase_timings_ms(phase_timings_ms)
        );
    }
    Ok(())
}
