//! Ending process groups and removing identity files.

use super::{ComponentIdentity, DriverContext, KILL_SETTLE};
use crate::environments::exec::{DriverError, io};
use std::path::Path;
use std::time::{Duration, Instant};

/// SIGTERM the group, wait up to `grace`, then SIGKILL and wait for it to
/// disappear. Called only after identity was proven `Alive`.
pub(super) fn terminate_group(pgid: i32, grace: Duration) -> Result<(), String> {
    let gone = || !super::super::identity::group_exists(pgid);
    // SAFETY: killpg only sends a signal to the proven group.
    unsafe { libc::killpg(pgid, libc::SIGTERM) };
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        if gone() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // SAFETY: as above.
    unsafe { libc::killpg(pgid, libc::SIGKILL) };
    let deadline = Instant::now() + KILL_SETTLE;
    while Instant::now() < deadline {
        if gone() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!("process group {pgid} survived SIGKILL"))
}

pub(super) fn mismatched(ctx: &DriverContext<'_>, identity: &ComponentIdentity) -> DriverError {
    DriverError::Unproven {
        component: ctx.component.name.clone(),
        detail: format!("recorded identity {identity:?} does not belong to this runtime"),
    }
}

pub(super) fn remove_file_if_present(
    path: &Path,
    what: impl Into<String>,
) -> Result<(), DriverError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(what)(error)),
    }
}
