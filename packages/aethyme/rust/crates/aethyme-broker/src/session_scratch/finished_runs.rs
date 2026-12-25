//! Finding the scratch directories of finished runs.

use super::*;

/// One finished command run ([`crate::command_temp`]) of a recorded scratch
/// directory: its marker in the done container and what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FinishedRun {
    pub(crate) name: String,
    pub(crate) marker: crate::command_temp::FinishedMarker,
}

impl FinishedRun {
    /// The run's path inside `record`'s directory (it stays in the live
    /// container until it is retired).
    pub(crate) fn path(&self, record: &ScratchRecord) -> PathBuf {
        record
            .path()
            .join(crate::command_temp::LIVE_CONTAINER)
            .join(&self.name)
    }
}

/// The verified sub-container `name` of `record`'s directory: a private
/// directory owned by this user on the pool's device.
pub(super) fn open_run_container(record: &ScratchRecord, name: &str) -> Result<OwnedFd, Refusal> {
    let verified = verify(record)?;
    let entry = openat_dir_nofollow(verified.container.as_raw_fd(), &record.entry)
        .map_err(|error| open_refusal(&error))?;
    let container =
        openat_dir_nofollow(entry.as_raw_fd(), name).map_err(|error| open_refusal(&error))?;
    let stat = fstat(container.as_raw_fd())
        .map_err(|error| Refusal::Failed(MoveFailure::io(MoveStep::Open, &error)))?;
    if !private_directory(&stat) {
        return Err(Refusal::ForeignContainer);
    }
    #[allow(clippy::unnecessary_cast)]
    let device = stat.st_dev as u64;
    if device != record.device {
        return Err(Refusal::CrossesDevice);
    }
    Ok(container)
}

/// Read the marker `name` in the done container, never following a link.
pub(super) fn read_marker(done: RawFd, name: &str) -> Option<crate::command_temp::FinishedMarker> {
    let stat = fstatat_nofollow(done, name).ok()?;
    if stat.st_mode & libc::S_IFMT != libc::S_IFREG {
        return None;
    }
    let c_marker = c_name(name).ok()?;
    // SAFETY: `c_marker` is NUL-terminated and `done` is open.
    let fd = checked(unsafe {
        libc::openat(
            done,
            c_marker.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    })
    .ok()?;
    // SAFETY: `fd` was just opened and is owned here.
    let file = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    let mut text = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(file, crate::command_temp::MARKER_MAX_BYTES as u64),
        &mut text,
    )
    .ok()?;
    serde_json::from_slice(&text).ok()
}

/// Finished runs of `record`'s directory, at most `limit`: markers (regular
/// files with a run name the broker writes) in its verified done container.
/// Anything else there is left alone. Read-only.
pub(crate) fn finished_runs(record: &ScratchRecord, limit: usize) -> Vec<FinishedRun> {
    finished_runs_after(record, None, limit).runs
}
