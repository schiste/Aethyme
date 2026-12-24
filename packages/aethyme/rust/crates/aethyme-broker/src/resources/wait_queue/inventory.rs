//! Listing and describing the waiters.

use super::*;

/// Public inventory of live waiters, each with its position in its own
/// resources' queues.
pub(in super::super) fn waiter_inventory(
    live: &[QueuedWaiter],
    now: i64,
) -> Vec<HostResourceWaiter> {
    live.iter()
        .map(|waiter| {
            let position = live
                .iter()
                .filter(|other| other.request_id != waiter.request_id)
                .filter(|other| other.arrival() < waiter.arrival())
                .filter(|other| other.shares_any(waiter.demands()))
                .count();
            HostResourceWaiter {
                request_id: waiter.request_id.clone(),
                repository: waiter.repository.clone(),
                run_id: waiter.run_id.clone(),
                waiter_pid: waiter.waiter_pid.and_then(|pid| u32::try_from(pid).ok()),
                position: u32::try_from(position).unwrap_or(u32::MAX),
                enqueued_at: waiter.enqueued_at,
                deadline_at: waiter.deadline_at,
                waited_ms: u64::try_from(now.saturating_sub(waiter.enqueued_at)).unwrap_or(0),
                times_skipped: waiter.times_skipped,
                demands: waiter
                    .demands()
                    .iter()
                    .map(|demand| HostResourceWaiterDemand {
                        kind: demand.kind.clone(),
                        resource: demand.value.clone(),
                        reserved: waiter.shares(demand),
                        units: demand.units,
                        limit: demand.limit,
                    })
                    .collect(),
            }
        })
        .collect()
}

/// Human summary of a queue standing for progress messages.
pub(crate) fn describe_queue(queue: &HostResourceQueueReport) -> String {
    let units_ahead = queue
        .resources
        .iter()
        .map(|standing| standing.units_ahead)
        .fold(0, u64::saturating_add);
    format!(
        "queue position {} ({} unit(s) ahead), waited {}ms, skipped {} time(s)",
        queue.position, units_ahead, queue.waited_ms, queue.times_skipped
    )
}
