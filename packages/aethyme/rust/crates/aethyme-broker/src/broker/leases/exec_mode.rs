//! Which supervision a guarded command runs under.

use super::*;

pub(super) fn select_guarded_exec_mode(
    force_supervised: bool,
    automatic_mode: impl FnOnce() -> crate::inline_exec_supervisor::GenericExecMode,
) -> crate::inline_exec_supervisor::GenericExecMode {
    if force_supervised {
        crate::inline_exec_supervisor::GenericExecMode::Supervised
    } else {
        automatic_mode()
    }
}
