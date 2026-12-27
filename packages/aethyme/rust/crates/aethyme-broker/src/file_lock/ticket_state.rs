//! Whether a queued ticket is still alive.

use super::*;

/// Whether a ticket's owner marked it aged (`aged=1`).
pub(super) fn lifecycle_ticket_aged(text: &str) -> bool {
    text.split_whitespace().any(|word| word == "aged=1")
}

/// Whether a waiter passed by `passed_by` distinct later arrivals, and with no
/// earlier arrival ahead of it since `eligible_since_ns`, has aged at `now_ns`.
pub(super) fn lifecycle_ticket_has_aged(
    passed_by: usize,
    eligible_since_ns: Option<u128>,
    now_ns: u128,
) -> bool {
    passed_by >= LIFECYCLE_TICKET_MAX_PASSES
        || eligible_since_ns.is_some_and(|since| {
            now_ns.saturating_sub(since) >= LIFECYCLE_TICKET_MAX_PASSED_FOR.as_nanos()
        })
}

pub(super) fn own_process_start() -> u64 {
    static START: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *START.get_or_init(|| {
        i32::try_from(std::process::id())
            .ok()
            .and_then(crate::gates::process_start_time)
            .unwrap_or(0)
    })
}

/// Judge one ticket against the host monotonic clock `now_ns`. `heartbeat_ns`
/// is the last heartbeat its contents carry; without one the enqueue time
/// stands in. File modification times are never consulted, so a wall-clock
/// jump cannot age a live ticket.
pub(super) fn lifecycle_ticket_state(
    name: &LifecycleTicketName,
    heartbeat_ns: Option<u128>,
    now_ns: u128,
) -> LifecycleTicketState {
    let last_beat = heartbeat_ns.unwrap_or(name.key.enqueue_ns);
    // Times well ahead of this clock were written before the last boot.
    let boot_slack = LIFECYCLE_TICKET_PRE_BOOT_SLACK.as_nanos();
    if name.key.enqueue_ns > now_ns.saturating_add(boot_slack)
        || last_beat > now_ns.saturating_add(boot_slack)
        || now_ns.saturating_sub(name.key.enqueue_ns) > LIFECYCLE_TICKET_MAX_AGE.as_nanos()
    {
        return LifecycleTicketState::Dead;
    }
    if name.key.pid != std::process::id() {
        if !crate::blockers::process_alive(i64::from(name.key.pid)) {
            return LifecycleTicketState::Dead;
        }
        if name.process_start != 0
            && let Some(current) = i32::try_from(name.key.pid)
                .ok()
                .and_then(crate::gates::process_start_time)
            && current != name.process_start
        {
            return LifecycleTicketState::Dead;
        }
    }
    if now_ns.saturating_sub(last_beat) > LIFECYCLE_TICKET_STALL.as_nanos() {
        LifecycleTicketState::Stalled
    } else {
        LifecycleTicketState::Live
    }
}
