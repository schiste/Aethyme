//! Sections of the doctor report.

use super::*;

/// Failed broker commands of the last day with the error each printed, so a
/// failure can be explained after the terminal that showed it is gone.
pub(super) fn render_recent_command_failures(failures: &[crate::RecentCommandFailure]) {
    if failures.is_empty() {
        return;
    }
    let now = crate::clock::epoch_ms();
    out!(
        "recent command failures: {} in the last day (newest first)",
        failures.len()
    );
    for failure in failures {
        let session = failure
            .session_id
            .map(|id| format!(" session {id}"))
            .unwrap_or_default();
        let exit = failure
            .exit_code
            .map(|code| format!(" exit {code}"))
            .unwrap_or_default();
        out!(
            "  {} ago{session}: {}{exit}: {}",
            crate::unpushed::describe_age(now.saturating_sub(failure.ts)),
            failure.command_surface,
            failure
                .message
                .as_deref()
                .unwrap_or("(no message recorded)"),
        );
    }
    out!("  all: aethyme broker advanced events --kind broker.command.failed");
}

/// Who is blocked on which broker lock or lease, longest wait first (#494).
pub(super) fn render_waiters(waiters: &[crate::CurrentWaiter]) {
    if waiters.is_empty() {
        return;
    }
    out!();
    out!("Waiting on locks and leases:");
    for waiter in waiters {
        out!("  {}", crate::waiters::describe(waiter));
    }
}

/// Doctor's view of committed work only this machine holds. Status carries
/// the same facts as advice rows; doctor lists them because it is where an
/// operator looks when asking "is anything at risk here?".
pub(super) fn render_unpushed_work(report: &crate::UnpushedWorkReport) {
    if report.is_empty() {
        return;
    }
    let now = crate::clock::epoch_ms();
    let age =
        |at: Option<i64>| crate::unpushed::describe_age(now.saturating_sub(at.unwrap_or(now)));
    out!(
        "unpushed work: {} {} with commits on no remote{}",
        report.sessions.len(),
        plural(report.sessions.len(), "session", "sessions"),
        if report.push_session_branches {
            ""
        } else {
            " (push lane not enabled: [delivery] push_session_branches)"
        }
    );
    for work in &report.sessions {
        out!(
            "  session {} {}: {} {}, oldest {} old [{}]",
            work.session_id,
            work.branch,
            work.unpushed_commits,
            plural(work.unpushed_commits as usize, "commit", "commits"),
            age(work.oldest_unpushed_at_ms),
            work.severity.as_str()
        );
        out!("    run: {}", work.command);
    }
    if let Some(integration) = &report.integration {
        out!(
            "  {}: {} {} {} lacks ({} on no remote), oldest {} old [{}]",
            integration.branch,
            integration.unpublished_commits,
            plural(
                integration.unpublished_commits as usize,
                "commit",
                "commits"
            ),
            integration.upstream_ref,
            integration.on_no_remote,
            age(integration.oldest_unpublished_at_ms),
            integration.severity.as_str()
        );
    }
    if !report.not_inspected_sessions.is_empty() {
        out!(
            "  not inspected within the time budget (unpushed work unknown): {} {}",
            plural(report.not_inspected_sessions.len(), "session", "sessions"),
            report
                .not_inspected_sessions
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}
