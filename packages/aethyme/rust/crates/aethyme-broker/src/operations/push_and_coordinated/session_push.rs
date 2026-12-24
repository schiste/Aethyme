//! Reconciling an unknown session push.

use super::*;

/// Settle an unknown push of a session's own branch from the remote, without
/// an operator. Its one destination must be the session's branch, read through
/// the verified push endpoint of the recorded repository. At exactly the
/// proposed commit it succeeded; still at the plan's old value
/// [`UNKNOWN_PUSH_SETTLE_AGE_MS`] after it ended, with its recorded provider
/// process and group proven gone, it did not happen. Only the
/// session's own lanes write that branch, so the observation cannot be another
/// session's write. Anything else (a third value, a deleted branch, the old
/// value too soon, a remote that does not answer) leaves it unknown.
pub(super) fn try_reconcile_session_push(
    broker: &mut Broker,
    operation: &CoordinatedOperation,
    deadline: AdmissionDeadline,
) -> Result<bool, BrokerOpError> {
    // A failure to settle someone else's row must not fail this writer: the
    // row simply stays unknown and blocks as it did.
    Ok(
        try_reconcile_session_push_inner(broker, operation, deadline).unwrap_or_else(|_| {
            crate::phase_telemetry::add("unknown_push_auto_reconcile_error", Duration::ZERO);
            false
        }),
    )
}

/// How long after an unknown push ended a remote still at the push's old
/// value counts as "it did not happen". A server applies the commands of a
/// fully received push within seconds; a transfer cut off this long ago that
/// has still not landed never will.
pub(super) const UNKNOWN_PUSH_SETTLE_AGE_MS: i64 = 10 * 60 * 1000;

/// How an unknown push of a session's own branch settles, from the outcome
/// the remote read classified, how long ago the push ended and whether the
/// process that carried it out is proven gone. At the proposed commit it
/// succeeded. At the old value it did not happen only when it ended
/// [`UNKNOWN_PUSH_SETTLE_AGE_MS`] ago *and* its recorded provider and that
/// provider's process group are gone: a provider still alive (a push the
/// broker lost track of, or one a broker that died left orphaned with no
/// deadline) may still land it. Otherwise it stays unknown, and the error is
/// the counter that says why.
pub(super) fn settle_unknown_session_push(
    outcome: Option<&str>,
    ended_ms_ago: i64,
    provider_gone: impl FnOnce() -> bool,
) -> Result<OperationStatus, &'static str> {
    match outcome {
        Some("succeeded") => Ok(OperationStatus::ReconciledSucceeded),
        Some("failed") if ended_ms_ago >= UNKNOWN_PUSH_SETTLE_AGE_MS => {
            if provider_gone() {
                Ok(OperationStatus::ReconciledFailed)
            } else {
                Err("unknown_push_auto_reconcile_provider_not_proven_gone")
            }
        }
        _ => Err("unknown_push_auto_reconcile_left_unknown"),
    }
}
