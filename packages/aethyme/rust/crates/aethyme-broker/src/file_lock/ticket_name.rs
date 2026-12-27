//! Ticket file names and heartbeats.

use super::*;

/// A ticket's file name,
/// `<deadline ns>.<enqueue ns>.<pid>.<process start>.<sequence>`.
pub(super) struct LifecycleTicketName {
    pub(super) key: LifecycleTicketKey,
    /// The process's start time as [`crate::gates::process_start_time`] gives
    /// it, or 0 when the platform could not say.
    pub(super) process_start: u64,
}

pub(super) fn lifecycle_ticket_file_name(key: LifecycleTicketKey, process_start: u64) -> String {
    format!(
        "{}.{}.{}.{process_start}.{}",
        key.deadline_ns, key.enqueue_ns, key.pid, key.sequence
    )
}

pub(super) fn parse_lifecycle_ticket_name(name: &str) -> Option<LifecycleTicketName> {
    let mut parts = name.split('.');
    let deadline_ns = parts.next()?.parse().ok()?;
    let enqueue_ns = parts.next()?.parse().ok()?;
    let pid = parts.next()?.parse().ok()?;
    let process_start = parts.next()?.parse().ok()?;
    let sequence = parts.next()?.parse().ok()?;
    if parts.next().is_some() || pid == 0 {
        return None;
    }
    Some(LifecycleTicketName {
        key: LifecycleTicketKey {
            deadline_ns,
            enqueue_ns,
            pid,
            sequence,
        },
        process_start,
    })
}

/// The heartbeat a ticket's contents carry, `heartbeat=<monotonic ns>`.
pub(super) fn lifecycle_ticket_heartbeat(text: &str) -> Option<u128> {
    text.split_whitespace()
        .find_map(|word| word.strip_prefix("heartbeat="))
        .and_then(|value| value.parse().ok())
}
