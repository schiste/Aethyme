//! How a supervised run ends: a refusal, or its report and exit code.

use super::*;

/// The exit for a run that never produced a report.
pub(super) fn run_failure(
    error: crate::HostResourceRunError,
    json: bool,
    request_id: &str,
    wait: std::time::Duration,
    wait_stats: Option<&crate::HostResourceWaitStats>,
) -> Result<UsageError, UsageError> {
    match error {
        crate::HostResourceRunError::Resource(crate::HostResourceError::Conflict {
            code,
            conflicts,
            ..
        }) if json => {
            emit_contention_advice(&code);
            eprintln!(
                "{}",
                serde_json::to_string(&ResourceAcquireFailure {
                    retryable: code == "resource_contention",
                    code: &code,
                    request_id,
                    waited_ms: wait_stats
                        .map_or(wait.as_millis(), |stats| { u128::from(stats.waited_ms) }),
                    conflicts: &conflicts,
                    queue: wait_stats.and_then(|stats| stats.final_queue.as_ref()),
                })?
            );
            Ok(UsageError::SilentExit(75))
        }
        error => {
            if let crate::HostResourceRunError::Resource(crate::HostResourceError::Conflict {
                code,
                ..
            }) = &error
            {
                emit_contention_advice(code);
            }
            Ok(error.into())
        }
    }
}

pub(super) fn finish_run(
    report: &crate::HostResourceRunReport,
    json: bool,
    phase_timings_ms: &std::collections::BTreeMap<String, u128>,
) -> Result<(), UsageError> {
    if json {
        eprintln!(
            "{}",
            serialize_timed_resource_run_report(report, phase_timings_ms)?
        );
    } else {
        eprintln!(
            "resource run: child={} cleanup={} final={} phases_ms=[{}]",
            report.child_exit_code,
            report
                .cleanup_exit_code
                .map_or_else(|| "not-requested".into(), |code| code.to_string()),
            report.final_lease_state.as_str(),
            format_phase_timings_ms(phase_timings_ms)
        );
    }
    let lifecycle_failed = report.authority_lost
        || report.cleanup_exit_code.is_some_and(|code| code != 0)
        || report.final_lease_state != crate::HostLeaseState::Released;
    let exit = if report.child_exit_code != 0 {
        report.child_exit_code
    } else if lifecycle_failed {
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
