//! Entering a scan batch or a deletion.

use super::*;

/// Before one batch of a read-only background walk (the shared preparation
/// cache measurement): on the installed pacer, sleep off what the previous
/// batch of `batch_entries` finished ahead of `entries_per_second` (the scan
/// rate limit, which bounds how fast the walk pulls entries into the kernel's
/// vnode and inode caches), then wait out memory pressure and wait at most
/// [`LOAD_BATCH_WAIT`] for elevated load to clear, never past `deadline`. A
/// [`PressureVerdict::MemoryBackoff`] asks the walk to stop. Without a pacer
/// (a foreground caller) it is always `Clear` and never sleeps.
pub(crate) fn before_unattended_scan_batch(
    deadline: Option<Instant>,
    batch_entries: u64,
    entries_per_second: u32,
) -> PressureVerdict {
    with_active(PressureVerdict::Clear, |pacer| {
        pacer.pay_scan_batch(batch_entries, entries_per_second, deadline);
        let verdict = pacer.checked_wait(deadline, LOAD_BATCH_WAIT);
        pacer.scan_batch_started = Some(pacer.clock.now());
        verdict
    })
}

/// The gate right before Git removes a whole checkout (with the GC lock
/// held): on the installed pacer, take the host deleter slot within
/// [`HOST_DELETER_ACQUIRE_WAIT`] and check memory pressure once it is held.
/// On [`DeletionGate::Proceed`] the slot stays held until
/// [`release_host_deleter_slot`], after the removal's charge. Without a
/// pacer (every foreground caller) it always proceeds and holds nothing.
pub(crate) fn enter_unattended_deletion() -> DeletionGate {
    ACTIVE.with(|active| match active.try_borrow_mut() {
        Ok(mut active) => active
            .as_mut()
            .map_or(DeletionGate::Proceed, UnattendedPacer::enter_deletion_now),
        // Refused because the pacer is borrowed: the refusal cannot be
        // stored on it, so it is kept beside it and the slice stops on it
        // like any other.
        Err(_) => {
            BORROWED_DELETION_REFUSAL.with(|refusal| refusal.set(Some(BORROWED_REFUSAL)));
            BORROWED_REFUSAL
        }
    })
}
