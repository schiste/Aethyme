//! Budgets of compact checkout passes.

use super::*;

/// Spend one worker admission on several fresh candidate checks, while keeping
/// the full archive reserve before each attempt. `false` leaves later rows due.
pub(in super::super) fn run_compact_checkout_candidates<T, E>(
    candidates: &[T],
    mut remaining: impl FnMut() -> Duration,
    mut attempt: impl FnMut(&T) -> Result<(), E>,
) -> Result<bool, E> {
    for candidate in candidates.iter().take(AUTO_COMPACT_CHECKOUT_BATCH_SIZE) {
        if remaining() < crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET {
            return Ok(false);
        }
        attempt(candidate)?;
    }
    Ok(true)
}

pub(in super::super) fn compact_checkout_worker_pass_budget(
    remaining: Duration,
    checkout_cleanup_due: bool,
) -> Option<Duration> {
    // The 90-second reserve caps scheduling; admission needs only enough
    // budget to preserve the full archive minimum after fresh index work.
    let cleanup_reserve = if checkout_cleanup_due {
        AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
    } else {
        Duration::ZERO
    };
    let compact_lane_remaining = remaining.saturating_sub(cleanup_reserve);
    (compact_lane_remaining >= AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM)
        .then_some(compact_lane_remaining.min(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE))
}

pub(in super::super) fn compact_checkout_pending_is_due(
    backfill_pending: bool,
    backfill_retry_after_ms: Option<i64>,
    next_outbox_due_ms: Option<i64>,
    now: i64,
) -> bool {
    (backfill_pending && backfill_retry_after_ms.is_none_or(|retry| retry <= now))
        || next_outbox_due_ms.is_some_and(|due| due <= now)
}
