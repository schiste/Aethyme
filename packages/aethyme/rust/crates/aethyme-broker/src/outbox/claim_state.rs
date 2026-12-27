//! Decide whether a claim or completion is still current.

use super::*;

/// Whether a worker still owns the exact, unexpired generation it claimed.
pub(crate) fn claim_is_current(
    status: DeliveryStatus,
    claimed_by: Option<&str>,
    current_generation: i64,
    claim_expires_at: Option<i64>,
    worker: &str,
    generation: i64,
    now_ms: i64,
) -> bool {
    status == DeliveryStatus::Claimed
        && claimed_by == Some(worker)
        && current_generation == generation
        && claim_expires_at.is_some_and(|expires_at| expires_at > now_ms)
}

/// The terminal/pending state after one fenced completion, including the
/// attempt cap that dead-letters a delivery after its final retry.
pub(crate) fn completion_state(
    completion: DeliveryCompletion,
    attempt_count: i64,
    now_ms: i64,
) -> (DeliveryStatus, Option<i64>) {
    match completion {
        DeliveryCompletion::Delivered => (DeliveryStatus::Delivered, Some(now_ms)),
        DeliveryCompletion::Retry if attempt_count >= MAX_DELIVERY_ATTEMPTS => {
            (DeliveryStatus::Failed, None)
        }
        DeliveryCompletion::Retry => (DeliveryStatus::Pending, None),
        DeliveryCompletion::Failed => (DeliveryStatus::Failed, None),
    }
}
