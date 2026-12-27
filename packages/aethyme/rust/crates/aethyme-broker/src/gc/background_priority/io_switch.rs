//! Switching disk traffic between yielding and ordinary.

use super::*;

/// Which disk policy the trash deleter should switch to, if any.
///
/// The deleter raises itself to `IOPOL_IMPORTANT` so it is not starved by a
/// busy disk, and that also lets it starve the foreground install beside it
/// (a 30-minute offline install used ~6 s of CPU while the catch-up removed
/// 17.7 GB on its volume). It yields back to the throttled tier while
/// foreground work runs on its volume and returns to `important` once that
/// work ends. A process whose policy was not `important` when the lap began
/// (the throttled worker, an operator's foreground drain on Linux) is never
/// switched: raising it would undo its own policy.
///
/// `Some(true)` means drop to the throttle, `Some(false)` means return to
/// `important`, `None` means leave the policy as it is.
pub(crate) fn trash_deleter_io_switch(
    base_policy: &str,
    yielding_now: bool,
    foreground_active: bool,
) -> Option<bool> {
    (base_policy == "important" && yielding_now != foreground_active).then_some(foreground_active)
}

/// Apply [`trash_deleter_io_switch`]'s answer: the throttle when `yielding`,
/// `important` otherwise. Whether the platform accepted it; always `false`
/// off macOS, where the deleter keeps its inherited idle class.
pub(crate) fn set_trash_deleter_io_yield(yielding: bool) -> bool {
    note_io_policy_change(platform::set_process_io_policy(if yielding {
        TRASH_DELETER_IOPOL_THROTTLE
    } else {
        TRASH_DELETER_IOPOL_IMPORTANT
    }))
}

/// Set the storage worker's recovery archive migration to an ordinary
/// process's disk policy (`ordinary`: leave the macOS background band, then
/// `IOPOL_IMPORTANT`) or back to `IOPOL_THROTTLE`. Process scope, like the
/// trash deleter: XNU throttles a thread whenever its process is throttled,
/// so the copy threads follow the process. Whether the platform accepted
/// it; always `false` off macOS, where the worker keeps its idle class.
pub(crate) fn set_storage_migration_io(ordinary: bool) -> bool {
    if ordinary {
        platform::leave_darwin_background();
    }
    note_io_policy_change(platform::set_process_io_policy(if ordinary {
        TRASH_DELETER_IOPOL_IMPORTANT
    } else {
        TRASH_DELETER_IOPOL_THROTTLE
    }))
}
