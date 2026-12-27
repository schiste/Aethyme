//! When an automatic redeploy is retried.

use crate::environments::exec::DriverError;
use crate::environments::lifecycle::LifecycleError;
use crate::environments::store::Transition;

/// Back off repeated automatic failures of the current revision. Identical
/// errors on earlier revisions count too, but each new revision gets one
/// attempt. Persisted history keeps the delay across supervisor restarts.
pub(super) fn automatic_retry_after(history: &[Transition], commit: &str) -> Option<i64> {
    let mut failures = 0u32;
    let mut last = None;
    let mut error_message: Option<&str> = None;
    for transition in history.iter().rev() {
        match transition.reason.as_str() {
            "redeployed" => break,
            "redeploy build failed" | "redeploy rolled back" => {
                let detail = transition.detail.as_ref();
                let failed_commit = detail
                    .and_then(|d| d.get("failed_commit"))
                    .and_then(|v| v.as_str());
                let message = detail
                    .and_then(|d| d.get("message"))
                    .and_then(|v| v.as_str());
                if failures == 0 {
                    if failed_commit != Some(commit) {
                        break;
                    }
                    last = Some(transition.at);
                    error_message = message;
                } else if failed_commit != Some(commit)
                    && (error_message.is_none() || message != error_message)
                {
                    break;
                }
                failures += 1;
            }
            _ => {}
        }
    }
    // The normal minimum interval already covers the first failure. Grow
    // from 30 minutes to a maximum of six hours on subsequent failures.
    if failures < 2 {
        return None;
    }
    let minutes = 30_i64 * (1_i64 << (failures - 2).min(4));
    last.map(|at| at.saturating_add(minutes.min(360) * 60_000))
}

/// Whether a failed build says nothing about the revision: the hook could
/// not be run or cleaned up, as opposed to exiting non-zero or timing out.
pub(super) fn is_transient(error: &LifecycleError) -> bool {
    matches!(error, LifecycleError::Driver(DriverError::Io { .. }))
}
