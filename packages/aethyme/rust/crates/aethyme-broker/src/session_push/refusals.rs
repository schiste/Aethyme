//! Refusal texts for a rejected or failed push.

use super::*;

/// The refusal for a remote tip this session neither contains nor pushed.
pub(super) fn foreign_remote_tip_refusal(
    session_id: i64,
    branch: &str,
    remote: &str,
    tip: &str,
) -> BrokerOpError {
    crate::phase_telemetry::add("push_refused_foreign_remote_tip", std::time::Duration::ZERO);
    refused(format!(
        "remote branch {remote}/{branch} is at {tip}, which this session's branch does not \
         contain and this session did not push (it is neither the oid broker push last \
         recorded nor one a succeeded push of this session sent), so broker push will not \
         replace it; nothing was pushed. {}",
        remote_tip_next_steps(session_id, branch, remote, tip)
    ))
}

/// What to run, in the session worktree, when the remote branch holds `tip`
/// (an oid, or `FETCH_HEAD` when it could not be read): inspect it, or merge
/// it so HEAD contains it and the next `broker push` is a plain push.
/// `broker sync` is not offered: it merges only the default branch.
pub(super) fn remote_tip_next_steps(
    session_id: i64,
    branch: &str,
    remote: &str,
    tip: &str,
) -> String {
    format!(
        "In the session worktree, inspect it with `git fetch {remote} {branch} && git log \
         HEAD..{tip}`; to keep it, run `git fetch {remote} {branch} && git merge {tip}`, then \
         `aethyme broker push --session {session_id}` (HEAD then contains it, so the push is a \
         plain fast-forward)"
    )
}

/// Whether Git refused the push because the remote ref was not where the
/// push expected it: a lease that no longer holds (`stale info`), or a plain
/// push the remote moved past (`fetch first`, `non-fast-forward`). Git prints
/// these on stderr, or on stdout with `--porcelain`.
pub(super) fn remote_tip_rejection(output: &str) -> bool {
    output.contains("[rejected]")
        && ["(stale info)", "(fetch first)", "(non-fast-forward)"]
            .iter()
            .any(|reason| output.contains(reason))
}

pub(super) fn operation_failure(
    phase: &'static str,
    report: &CoordinatedOperationReport,
) -> BrokerOpError {
    if report.operation.status == crate::OperationStatus::OutcomeUnknown {
        BrokerOpError::CoordinatedOperationBlocked {
            repository: report.operation.repository.clone(),
            operation_id: report.operation.id,
            recovery: UnknownOutcomeRecovery::from_operation(&report.operation),
        }
    } else {
        BrokerOpError::SessionPushFailed {
            phase,
            operation_id: report.operation.id,
            status: report.operation.status.as_str(),
            stderr: push_failure_output(
                &report.stdout,
                &report.stderr,
                report.stdout_truncated,
                report.stderr_truncated,
            ),
        }
    }
}
