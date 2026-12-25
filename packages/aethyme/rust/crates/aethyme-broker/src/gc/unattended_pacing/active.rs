//! Running a step with the installed pacer.

use super::*;

pub(super) fn with_active<T>(default: T, operation: impl FnOnce(&mut UnattendedPacer) -> T) -> T {
    ACTIVE.with(|active| match active.try_borrow_mut() {
        Ok(mut active) => active.as_mut().map_or(default, operation),
        Err(_) => default,
    })
}

/// [`with_active`] for a deletion gate: `no_pacer` when none is installed
/// (foreground), but `refused` when the installed pacer is already borrowed,
/// so a gate never lets a deletion through unserialised by accident.
pub(super) fn with_active_gate<T>(
    no_pacer: T,
    refused: T,
    operation: impl FnOnce(&mut UnattendedPacer) -> T,
) -> T {
    ACTIVE.with(|active| match active.try_borrow_mut() {
        Ok(mut active) => active.as_mut().map_or(no_pacer, operation),
        Err(_) => refused,
    })
}
