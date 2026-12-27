//! The handoff of a verification slot between gates.

use super::*;

/// A verification slot a gate run gives back while it waits for admission
/// (host load, owner locks, host resources) and takes again before it
/// executes.
///
/// A submit holds one of a few verification slots. Waiting for a build cache
/// inside one let a single long build fill every slot with submits that were
/// only queued, and every other submit, including ones needing no such
/// resource, then waited for a slot with no bound. With a handoff, a slot
/// holder never blocks on admission: a contended gate releases its slot, waits
/// with no slot, and re-acquires one only once it holds everything it needs,
/// so every slot holder is materializing or executing and each slot frees
/// within a gate timeout. Nothing that waits for a slot is waited on by a slot
/// holder, so the order cannot deadlock.
pub(crate) trait VerificationSlotHandoff {
    /// Give the slot back. Its checkout belongs to whoever takes it next;
    /// `store` records it in the trash when it is moved there.
    fn release(&self, store: &BrokerStore);
    /// Take a slot again, ahead of new arrivals, and materialize the same
    /// commit in it, calling `keepalive` while waiting so held leases can be
    /// renewed. `Ok(None)` when no slot freed within the handoff's bound
    /// ([`SLOT_WAIT_WHILE_HOLDING_ADMISSION`] in production): the gate then
    /// gives back what it holds and queues for it again.
    fn reacquire(
        &self,
        keepalive: &mut dyn FnMut(),
    ) -> Result<Option<GitRepo>, crate::broker::BrokerOpError>;
    /// How many times one gate may hand its resources back and queue again
    /// after a slot wait reached its bound, before it is deferred.
    fn requeue_limit(&self) -> u32 {
        MAX_SLOT_WAIT_REQUEUES
    }
}

/// How many times a gate re-queues for its resources after finding no slot
/// within [`SLOT_WAIT_WHILE_HOLDING_ADMISSION`] before it is deferred (before
/// it starts, retryable, with no verdict), as an exhausted resource wait is.
/// Without a cap a steady stream of long gates could keep a submit cycling
/// between the resource queue and the slot pool for ever.
pub(crate) const MAX_SLOT_WAIT_REQUEUES: u32 = 2;

/// How long a gate holding its host resources and owner locks waits for a
/// verification slot before it gives them back and queues for them again.
///
/// Re-acquirers take freed slots ahead of new arrivals, and every slot holder
/// is materializing or executing, so a slot usually frees within one gate
/// run. While it waits, though, the gate holds an exclusive cache lease and
/// host build units that other gates could be using; past this bound it hands
/// them on (FIFO, through the resource queue) rather than sit on them for as
/// long as four other gates take to run.
pub(crate) const SLOT_WAIT_WHILE_HOLDING_ADMISSION: Duration = Duration::from_secs(300);
