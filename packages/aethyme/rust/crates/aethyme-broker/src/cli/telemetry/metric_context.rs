//! The session, repository and wrapped failure of the current command.

use super::*;

pub(in super::super) fn set_metric_session(id: i64) {
    super::super::interrupted::note_session(id);
    METRIC_SESSION_ID.with(|slot| slot.set(Some(id)));
}

/// Preserve the repository context of a command that can remove its own cwd.
pub(in super::super) fn set_metric_repository(root: &std::path::Path) {
    super::super::interrupted::note_repository(root);
    METRIC_REPOSITORY.with(|path| *path.borrow_mut() = Some(root.to_path_buf()));
}

pub(super) fn metric_session() -> Option<i64> {
    METRIC_SESSION_ID.with(std::cell::Cell::get)
}

pub(super) fn take_wrapped_command_failure() -> bool {
    WRAPPED_COMMAND_FAILURE.with(|flag| flag.replace(false))
}
