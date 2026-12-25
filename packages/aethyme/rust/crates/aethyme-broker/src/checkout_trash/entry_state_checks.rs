//! The state of one trash entry.

use super::*;

/// When the entry `name` was created (its leading epoch milliseconds).
pub(crate) fn entry_created_ms(name: &str) -> Option<i64> {
    name.split('-').next()?.parse().ok()
}

/// Whether a pending row can never be confirmed by the deleter (its
/// creator's start time is unknown) and is older than a day.
pub(crate) fn stale_unconfirmable(name: &str, row: &TrashRow, now_ms: i64) -> bool {
    row.pending
        && row.creator_started_ms <= 0
        && entry_created_ms(name)
            .is_some_and(|created| now_ms.saturating_sub(created) > STALE_PENDING_AFTER_MS)
}

/// What one look at the trash finds for a row's entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrashEntryState {
    /// A real directory with the recorded device and inode.
    Matches,
    /// The trash exists, already marked as the broker's, on the device the
    /// row recorded, and holds no entry by that name: the rename never
    /// happened (or the entry is long gone), so nothing exists to delete.
    Missing,
    /// Something else is there (another inode, a file or a link), or the
    /// recorded inode on another device (the volume was mounted again): it
    /// is never deleted.
    Mismatch(IdentityMismatch),
    /// The trash cannot be read as it was: absent (an unmounted volume, a
    /// cleared temporary directory), unmarked, foreign, not named
    /// [`TRASH_DIR`], on another device with no entry by that name, or the
    /// look failed. Nothing is concluded.
    TrashUnavailable,
}

/// [`TrashEntryState`] of `name` in `trash_dir`, the directory the row is
/// recorded under. Unlike [`open_trash`] it never creates the trash: a trash
/// created now (on an empty mount point, say) would make every entry look
/// missing.
pub(crate) fn trash_entry_state(trash_dir: &Path, name: &str, row: &TrashRow) -> TrashEntryState {
    if trash_dir.file_name().and_then(|name| name.to_str()) != Some(TRASH_DIR) {
        return TrashEntryState::TrashUnavailable;
    }
    let Some(pool) = trash_dir.parent() else {
        return TrashEntryState::TrashUnavailable;
    };
    let Ok(pool_fd) = open_dir_nofollow(pool) else {
        return TrashEntryState::TrashUnavailable;
    };
    let Ok(trash_fd) = openat_dir_nofollow(pool_fd.as_raw_fd(), TRASH_DIR) else {
        return TrashEntryState::TrashUnavailable;
    };
    let Ok(trash) = fstat(trash_fd.as_raw_fd()) else {
        return TrashEntryState::TrashUnavailable;
    };
    // SAFETY: `geteuid` has no preconditions.
    let uid = unsafe { libc::geteuid() };
    #[allow(clippy::unnecessary_cast)]
    let on_recorded_device = trash.st_dev as u64 == row.device;
    if !is_directory(&trash)
        || trash.st_uid != uid
        || trash.st_mode & 0o077 != 0
        || fstatat_nofollow(trash_fd.as_raw_fd(), TRASH_MARKER).is_err()
    {
        return TrashEntryState::TrashUnavailable;
    }
    match fstatat_nofollow(trash_fd.as_raw_fd(), name) {
        Ok(stat) => match identity_mismatch(&stat, row) {
            None if on_recorded_device => TrashEntryState::Matches,
            None => TrashEntryState::TrashUnavailable,
            Some(cause) => TrashEntryState::Mismatch(cause),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && on_recorded_device => {
            TrashEntryState::Missing
        }
        Err(_) => TrashEntryState::TrashUnavailable,
    }
}
