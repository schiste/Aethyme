//! The outcome of a preparation step.

use super::*;

pub(super) fn preparation_cache_kind(policy: PreparationCachePolicy) -> &'static str {
    match policy {
        PreparationCachePolicy::WorktreeLocal => "worktree_local",
        PreparationCachePolicy::RepositoryShared => "repository_shared",
    }
}

/// Whether a step's command succeeded: its own exit, not the ownership
/// audit folded into `report.ok`.
///
/// The audit attributes to the step every tracked path that changed in the
/// checkout while the step ran. A preparation runs in a session worktree its
/// agent keeps editing, and on a loaded volume one step ran for minutes, so
/// the agent's own edits were charged to the install: on the busiest
/// repository on 2026-12-12, 26 preparations whose command exited 0 were
/// recorded as `step ... failed with exit Some(0)`, each a guarded-exec
/// out-of-lease write of the agent's source files, and each threw its whole
/// install away and ran it again. What a step must produce is checked by its
/// declared outputs; the audit's findings are reported, not fatal.
pub(super) fn preparation_step_succeeded(report: &crate::GuardedExecReport) -> bool {
    report.command_success && !report.command_timed_out
}

/// Say that the checkout changed outside the step's declared outputs while
/// it ran, without failing it (see [`preparation_step_succeeded`]).
pub(super) fn warn_preparation_step_ownership(
    session_id: i64,
    step: &str,
    report: &crate::GuardedExecReport,
) {
    crate::phase_telemetry::add("prepare_step_ownership_audit_ignored", Duration::ZERO);
    let mut paths: Vec<&str> = report
        .outside_lease_paths
        .iter()
        .chain(report.foreign_paths.iter())
        .map(String::as_str)
        .collect();
    paths.sort_unstable();
    paths.dedup();
    let shown = paths.iter().take(5).copied().collect::<Vec<_>>().join(", ");
    let more = paths.len().saturating_sub(5);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    eprintln!(
        "warning: session {session_id}'s preparation step {step:?} succeeded, and tracked paths \
         changed in the checkout while it ran ({shown}{more}); they are kept as they are and \
         the step is not failed for them: check they are your own edits"
    );
}

/// The outcome of a step whose command returned a report: the command's own
/// exit, not the ownership audit folded into `report.ok`.
pub(super) fn preparation_step_outcome(report: &crate::GuardedExecReport) -> &'static str {
    if report.command_timed_out {
        "timed_out"
    } else if report.command_success {
        "ok"
    } else {
        "failed"
    }
}
