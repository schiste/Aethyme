//! What a wrapped command changed and how it ended.

use super::*;

pub(super) fn changed_paths_remaining(report: &crate::GuardedExecReport) -> Vec<String> {
    let mut paths = report.touched_paths.clone();
    paths.extend(report.new_untracked_paths.iter().cloned());
    paths.sort();
    paths.dedup();
    paths
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ExecOutcome {
    Passed,
    TimedOut,
    CommandFailed,
    OwnershipFailed,
    TimedOutAndOwnershipFailed,
    CommandAndOwnershipFailed,
}

/// The process exit code for a wrapped command that failed on its own: its own
/// code when it is a valid non-zero `u8`, otherwise a plain failure.
pub(super) fn wrapped_command_exit_code(exit_code: Option<i32>) -> u8 {
    exit_code
        .and_then(|code| u8::try_from(code).ok())
        .filter(|code| *code != 0)
        .unwrap_or(crate::exit_status::FAILED)
}

pub(super) fn exec_outcome(report: &crate::GuardedExecReport) -> ExecOutcome {
    if report.command_timed_out {
        return if report.ownership_ok {
            ExecOutcome::TimedOut
        } else {
            ExecOutcome::TimedOutAndOwnershipFailed
        };
    }
    match (report.command_success, report.ownership_ok) {
        (true, true) => ExecOutcome::Passed,
        (false, true) => ExecOutcome::CommandFailed,
        (true, false) => ExecOutcome::OwnershipFailed,
        (false, false) => ExecOutcome::CommandAndOwnershipFailed,
    }
}

pub(super) fn exec_ownership_next_actions(report: &crate::GuardedExecReport) -> Vec<String> {
    let mut actions = Vec::new();
    for path in &report.outside_lease_paths {
        if report
            .foreign_paths
            .iter()
            .any(|foreign| crate::leases::paths_overlap(foreign, path))
        {
            continue;
        }
        if path.starts_with('-') {
            actions.push(format!(
                "Coordinate ownership of the leading-dash path {}; preserve its existing changes before proceeding.",
                crate::broker::shell_quote(path),
            ));
        } else {
            actions.push(format!(
                "aethyme broker advanced leases claim {} --session {}",
                crate::broker::shell_quote(path),
                report.session_id,
            ));
        }
    }
    for path in &report.foreign_paths {
        actions.push(format!(
            "Preserve the adoption-time foreign changes in {} and coordinate with their owner before proceeding.",
            crate::broker::shell_quote(path),
        ));
    }
    actions
}
