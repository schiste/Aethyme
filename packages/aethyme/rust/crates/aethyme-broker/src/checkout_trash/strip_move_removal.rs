//! Moving one regenerable directory into the trash.

use super::*;

/// Move the directory `relative` (slash-separated, inside `worktree`, which
/// sits directly inside the broker-owned pool `pool`) into the pool's trash
/// with one exclusive same-volume rename, without reading its contents.
///
/// Every component is opened relative to its parent's descriptor without
/// following a link, and must be a real directory on the checkout's device
/// (no symlink, no mount point crossed); the trash must be on that device
/// too, so the rename is O(1) and never a copy. The row is recorded pending
/// before the rename, exactly as for a checkout; nothing is unlinked here.
/// The caller has already proved the directory regenerable, ignored, free of
/// tracked files, and the checkout unused.
pub(crate) fn move_directory_to_trash(
    pool: &Path,
    worktree: &Path,
    relative: &str,
    session_id: i64,
    record_pending: &mut dyn FnMut(&Path, &str, TrashRow) -> Result<(), &'static str>,
) -> Result<StrippedDirectory, StripMoveRefusal> {
    use StripMoveRefusal::{CrossesDevice, NotARealDirectory};
    use StripMoveStep::{Pool, RecordPending, Rename, Stat, TrashOpen};
    let failed = |step: StripMoveStep, cause: &'static str, message: String| {
        StripMoveRefusal::Failed(StripMoveFailure {
            step,
            cause,
            message,
        })
    };
    let _span = crate::phase_telemetry::span("checkout_strip_move");
    if worktree.parent() != Some(pool) {
        return Err(failed(
            Pool,
            "not_in_pool",
            format!(
                "{} is not directly inside the pool {}",
                worktree.display(),
                pool.display()
            ),
        ));
    }
    let checkout_name = worktree
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            failed(
                Pool,
                "no_name",
                format!("{} has no usable name", worktree.display()),
            )
        })?
        .to_owned();
    let components = relative.split('/').collect::<Vec<_>>();
    if components
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == ".." || part.contains('\0'))
    {
        return Err(NotARealDirectory(format!("invalid path {relative:?}")));
    }
    let Some((last, parents)) = components.split_last() else {
        return Err(NotARealDirectory(format!("invalid path {relative:?}")));
    };
    let trash = open_trash_classified(pool)
        .map_err(|error| failed(TrashOpen, error.cause, error.message))?;
    let checkout = openat_dir_nofollow(trash.pool.as_raw_fd(), &checkout_name)
        .map_err(|error| NotARealDirectory(format!("cannot open the checkout: {error}")))?;
    let checkout_device = fstat(checkout.as_raw_fd())
        .map_err(|error| StripMoveRefusal::Failed(StripMoveFailure::io(Stat, &error)))?
        .st_dev;
    let trash_device = fstat(trash.trash.as_raw_fd())
        .map_err(|error| StripMoveRefusal::Failed(StripMoveFailure::io(Stat, &error)))?
        .st_dev;
    if trash_device != checkout_device {
        return Err(CrossesDevice);
    }
    let mut parent = checkout;
    for part in parents {
        let next = openat_dir_nofollow(parent.as_raw_fd(), part).map_err(|error| {
            NotARealDirectory(format!(
                "{part} in {relative} is not a real directory: {error}"
            ))
        })?;
        if fstat(next.as_raw_fd())
            .map_err(|error| StripMoveRefusal::Failed(StripMoveFailure::io(Stat, &error)))?
            .st_dev
            != checkout_device
        {
            return Err(CrossesDevice);
        }
        parent = next;
    }
    let source = fstatat_nofollow(parent.as_raw_fd(), last)
        .map_err(|error| NotARealDirectory(format!("cannot inspect {relative}: {error}")))?;
    if !is_directory(&source) {
        return Err(NotARealDirectory(format!(
            "{relative} is not a real directory"
        )));
    }
    if source.st_dev != checkout_device {
        return Err(CrossesDevice);
    }
    let entry = new_entry_name(session_id);
    let (creator_pid, creator_started_ms) = this_process_identity();
    #[allow(clippy::unnecessary_cast)]
    let mut row = TrashRow {
        device: source.st_dev as u64,
        inode: source.st_ino as u64,
        session_id,
        failures: 0,
        pending: true,
        creator_pid,
        creator_started_ms,
        stripped: true,
        scratch: false,
        verification: false,
        identity_mismatch: None,
        environments_pending: false,
    };
    record_pending(&trash.path, &entry, row).map_err(|cause| {
        failed(
            RecordPending,
            cause,
            format!("cannot record the pending trash row for {relative}: {cause}"),
        )
    })?;
    rename_noreplace(parent.as_raw_fd(), last, trash.trash.as_raw_fd(), &entry).map_err(
        |error| {
            if error.raw_os_error() == Some(libc::EXDEV) {
                CrossesDevice
            } else {
                StripMoveRefusal::Failed(StripMoveFailure {
                    step: Rename,
                    cause: errno_cause(&error),
                    message: format!("cannot move {relative} into the trash: {error}"),
                })
            }
        },
    )?;
    crate::phase_telemetry::add("checkout_strip_directory_trashed", Duration::ZERO);
    row.pending = false;
    Ok(StrippedDirectory {
        trash_dir: trash.path.clone(),
        entry,
        row,
    })
}
