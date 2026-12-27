//! Checking a recorded scratch directory is still the one the broker made.

use super::*;

/// A recorded directory proven to be the one the broker created.
pub(crate) struct Verified {
    pub(super) container: OwnedFd,
}

/// Prove `record` names the directory the broker created: see the module
/// documentation. Read-only.
pub(crate) fn verify(record: &ScratchRecord) -> Result<Verified, Refusal> {
    if !is_entry_name_for(&record.entry, record.session_id) || !plain_absolute(&record.pool) {
        return Err(Refusal::NotARecordedScratch);
    }
    let pool_fd = open_path_without_links(&record.pool)?;
    #[allow(clippy::unnecessary_cast)]
    let pool_device = fstat(pool_fd.as_raw_fd())
        .map_err(|error| Refusal::Failed(MoveFailure::io(MoveStep::Open, &error)))?
        .st_dev as u64;
    let container = open_container(pool_fd.as_raw_fd(), pool_device)?;
    let stat = fstatat_nofollow(container.as_raw_fd(), &record.entry).map_err(|error| {
        if error.raw_os_error() == Some(libc::ENOENT) {
            Refusal::Missing
        } else {
            Refusal::Failed(MoveFailure::io(MoveStep::Inspect, &error))
        }
    })?;
    if !is_directory(&stat) {
        return Err(Refusal::NotARealDirectory);
    }
    #[allow(clippy::unnecessary_cast)]
    let (device, inode) = (stat.st_dev as u64, stat.st_ino as u64);
    if device != pool_device {
        return Err(Refusal::CrossesDevice);
    }
    if (device, inode) != (record.device, record.inode) {
        return Err(Refusal::IdentityChanged);
    }
    Ok(Verified { container })
}

/// Re-identify `record` after its volume was remounted, which gives every
/// directory on it a new device number while inode numbers stay: the record
/// is updated only when the pool's current device differs from the
/// recorded one and, on that current device, the container is the broker's
/// (private, owned by this user, carrying its marker), the entry name is the
/// one bound to the record's session, and the entry is a real directory
/// with the recorded inode. Anything else refuses, and the caller keeps the
/// directory. Read-only; the caller stores the returned record.
pub(crate) fn reidentify(record: &ScratchRecord) -> Result<ScratchRecord, Refusal> {
    if !is_entry_name_for(&record.entry, record.session_id) || !plain_absolute(&record.pool) {
        return Err(Refusal::NotARecordedScratch);
    }
    let pool_fd = open_path_without_links(&record.pool)?;
    #[allow(clippy::unnecessary_cast)]
    let pool_device = fstat(pool_fd.as_raw_fd())
        .map_err(|error| Refusal::Failed(MoveFailure::io(MoveStep::Open, &error)))?
        .st_dev as u64;
    if pool_device == record.device {
        // Same device: a different inode is another directory, not a remount.
        return Err(Refusal::IdentityChanged);
    }
    let container = open_container(pool_fd.as_raw_fd(), pool_device)?;
    let stat = fstatat_nofollow(container.as_raw_fd(), &record.entry).map_err(|error| {
        if error.raw_os_error() == Some(libc::ENOENT) {
            Refusal::Missing
        } else {
            Refusal::Failed(MoveFailure::io(MoveStep::Inspect, &error))
        }
    })?;
    if !is_directory(&stat) {
        return Err(Refusal::NotARealDirectory);
    }
    #[allow(clippy::unnecessary_cast)]
    let (device, inode) = (stat.st_dev as u64, stat.st_ino as u64);
    if device != pool_device {
        return Err(Refusal::CrossesDevice);
    }
    if inode != record.inode {
        return Err(Refusal::IdentityChanged);
    }
    crate::phase_telemetry::add("session_scratch_reidentified", Duration::ZERO);
    Ok(ScratchRecord {
        device,
        ..record.clone()
    })
}
