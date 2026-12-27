//! Waiting for the lifecycle lock.

use super::*;

/// What one queued claim saw while it waited, for its telemetry and refusal.
#[derive(Default)]
pub(super) struct LifecycleQueueObservation {
    /// Live waiters ahead of this one when it queued.
    pub(super) position_at_enqueue: usize,
    /// Live waiters, this one excluded, when it queued.
    pub(super) length_at_enqueue: usize,
    /// The command holding the lock when this one first found it held.
    pub(super) waited_behind: Option<String>,
    /// Whether this claim got a ticket; without one it polls unordered, as
    /// binaries before the queue did.
    pub(super) ticketed: bool,
    /// Distinct later arrivals seen ahead of this claim.
    pub(super) passed_by: usize,
    /// Whether the claim aged (see [`LIFECYCLE_TICKET_MAX_PASSES`]).
    pub(super) aged: bool,
}

/// Wait for the lifecycle lock in ticket order. Each waiter keeps a ticket
/// under `.aethyme/run` naming its deadline (enqueue time plus its wait budget),
/// its enqueue time, PID, process start time and a sequence, all times on the
/// host's monotonic clock. Tickets are served earliest deadline first, ties by
/// enqueue time, then PID and sequence, so a short-budget caller such as gate
/// admission goes ahead of a `start` with three minutes to spare. An arrival
/// with budget `b` goes ahead of an earlier waiter only while that waiter
/// still has more than `b` seconds left.
///
/// Deadline order alone would let a steady stream of short budgets keep a long
/// waiter back until its last seconds, so tickets age. Once a waiter has been
/// passed by [`LIFECYCLE_TICKET_MAX_PASSES`] later arrivals, or has had no
/// earlier arrival ahead of it for [`LIFECYCLE_TICKET_MAX_PASSED_FOR`],
/// whichever comes first, it writes `aged=1` into its ticket. Aged tickets rank
/// before every unaged one, among themselves in enqueue order. The rank is
/// derived from each ticket's name and contents alone, so every process sees
/// the same total order. A waiter is therefore passed by at most three later
/// arrivals it saw, or for at most 20 s, before only earlier arrivals and the
/// current holder stand between it and the lock.
///
/// Only the waiter with no live ticket ahead tries the lock. A ticket whose
/// process has exited, or whose PID now belongs to another process, is
/// removed; one whose live process stopped writing heartbeats is passed over.
/// Older binaries keep no ticket and may still take the lock out of turn; that
/// costs order, never exclusion, which the flock alone provides.
///
/// Records the wait, the queue position and the holder it waited behind on
/// every outcome, the timeout included, and the hold time when the guard drops.
pub(crate) fn acquire_repository_lifecycle_lock_with_wait(
    main_root: &Path,
    wait: Duration,
) -> io::Result<ExclusiveFileLock> {
    let started = Instant::now();
    let mut observation = LifecycleQueueObservation::default();
    let result = acquire_lifecycle_lock_in_turn(
        main_root,
        wait,
        started,
        &mut observation,
        LifecycleClaimKind::Foreground,
    );
    let waited = started.elapsed();
    crate::phase_telemetry::add("lifecycle_lock_wait", waited);
    crate::phase_telemetry::attach(
        "lifecycle_lock",
        serde_json::json!({
            "claim": LifecycleClaimKind::Foreground.as_str(),
            "outcome": match &result {
                Ok(_) => "acquired",
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => "timeout",
                Err(_) => "failed",
            },
            "wait_ms": u64::try_from(waited.as_millis()).unwrap_or(u64::MAX),
            "queue_position_at_enqueue": observation.position_at_enqueue,
            "queue_length_at_enqueue": observation.length_at_enqueue,
            "queued": observation.ticketed,
            "passed_by_later_arrivals": observation.passed_by,
            "aged": observation.aged,
            "waited_behind": observation.waited_behind,
            "holder_operation": lifecycle_operation(),
        }),
    );
    let mut lock = result?;
    lock.lifecycle_held_since = Some((Instant::now(), LifecycleClaimKind::Foreground));
    Ok(lock)
}

/// How long a waiter sleeps before looking again: the head tries the lock
/// often, everyone behind it only rescans.
pub(super) fn lifecycle_poll_interval(ahead: usize) -> Duration {
    if ahead == 0 {
        LIFECYCLE_LOCK_POLL
    } else {
        LIFECYCLE_QUEUED_POLL
    }
}
