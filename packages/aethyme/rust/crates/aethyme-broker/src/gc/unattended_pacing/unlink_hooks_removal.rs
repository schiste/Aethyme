//! The hooks deletion code calls around each unlink.

use super::*;

/// Tree-removal hook before one unlink. Without an installed pacer (every
/// foreground caller) this always permits the unlink immediately.
pub(crate) fn before_unattended_unlink(deadline: Option<Instant>) -> bool {
    with_active_gate(true, false, |pacer| pacer.before_unlink(deadline))
}

/// Tree-removal hook after one successful unlink.
pub(crate) fn after_unattended_unlink(logical_bytes: u64) {
    with_active((), |pacer| pacer.after_unlink(logical_bytes));
}

/// Charge `entries` unlinks made in one burst outside tree removal (Git
/// removing a whole checkout, which took `removal_spent`) to the installed
/// pacer: it credits Git's own removal time at the configured rate, sleeps
/// off the rest of their share of the bucket (never lifted for disk
/// pressure), waits out memory pressure and is throttled by load as it
/// would be for its own unlinks, never past `deadline`. Call it with no lock held: the sleep is
/// the throttle. Without a pacer (every foreground caller) it charges
/// nothing and returns at once.
pub(crate) fn charge_bulk_unattended_removal(
    entries: u64,
    removal_spent: Duration,
    deadline: Option<Instant>,
) -> BulkCharge {
    with_active(BulkCharge::default(), |pacer| {
        pacer.charge_bulk(entries, removal_spent, deadline)
    })
}

/// Before an unattended removal starts: on the installed pacer, wait out
/// memory pressure and wait at most [`LOAD_GATE_WAIT`] for elevated load to
/// clear, never past `deadline`. [`PressureVerdict::MemoryBackoff`] means
/// memory pressure outlasted the pause budget or the deadline and the
/// removal must not start; [`PressureVerdict::LoadThrottled`] means load
/// stayed elevated and the removal proceeds at the caller's throttled rate.
/// Without a pacer (every foreground caller) it is always `Clear`.
pub(crate) fn unattended_pressure_check(deadline: Option<Instant>) -> PressureVerdict {
    with_active(PressureVerdict::Clear, |pacer| {
        pacer.pressure_check(deadline)
    })
}
