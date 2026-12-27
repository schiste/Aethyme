//! Moving a verified scratch directory to the trash.

use super::*;

/// A scratch directory moved into the pool's trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrashedScratch {
    pub(crate) trash_dir: PathBuf,
    pub(crate) entry: String,
    pub(crate) row: crate::checkout_trash::TrashRow,
}

/// Move the recorded directory into its pool's checkout trash with one
/// exclusive same-volume rename, after [`verify`]. The trash row is recorded
/// pending (through `record_pending`) before the rename, exactly as for a
/// checkout, and the identity is checked again right before it. Nothing is
/// unlinked here; the caller has proved no process uses the directory.
pub(crate) fn move_to_trash(
    record: &ScratchRecord,
    record_pending: &mut dyn FnMut(
        &Path,
        &str,
        crate::checkout_trash::TrashRow,
    ) -> Result<(), String>,
) -> Result<TrashedScratch, Refusal> {
    let _span = crate::phase_telemetry::span("session_scratch_move");
    let verified = verify(record).inspect_err(|refusal| {
        crate::phase_telemetry::add(refusal.counter(), Duration::ZERO);
    })?;
    let trash = open_trash_for_move(&record.pool).inspect_err(|refusal| {
        crate::phase_telemetry::add(refusal.counter(), Duration::ZERO);
    })?;
    if trash.device != record.device {
        crate::phase_telemetry::add(Refusal::CrossesDevice.counter(), Duration::ZERO);
        return Err(Refusal::CrossesDevice);
    }
    let trash = trash.trash;
    let entry = crate::checkout_trash::new_entry_name(record.session_id);
    let (creator_pid, creator_started_ms) = crate::checkout_trash::this_process_identity();
    let mut row = crate::checkout_trash::TrashRow {
        device: record.device,
        inode: record.inode,
        session_id: record.session_id,
        failures: 0,
        pending: true,
        creator_pid,
        creator_started_ms,
        stripped: true,
        scratch: true,
        verification: false,
        identity_mismatch: None,
        environments_pending: false,
    };
    record_pending(trash.path(), &entry, row).map_err(|_| {
        let refusal = Refusal::Failed(STORE_FAILURE);
        crate::phase_telemetry::add(refusal.counter(), Duration::ZERO);
        refusal
    })?;
    // The identity once more, on the pinned container, right before the
    // rename: a directory swapped in since `verify` is never moved. A swap
    // between this check and the rename (microseconds, by a process of this
    // same user inside a private 0700 container) is not excluded; the
    // rename then moves the swapped-in directory into the trash, where the
    // deleter's own identity check against this row (device and inode)
    // refuses to delete it.
    let still = fstatat_nofollow(verified.container.as_raw_fd(), &record.entry).is_ok_and(|stat| {
        #[allow(clippy::unnecessary_cast)]
        let identity = (stat.st_dev as u64, stat.st_ino as u64);
        is_directory(&stat) && identity == (record.device, record.inode)
    });
    if !still {
        crate::phase_telemetry::add(Refusal::IdentityChanged.counter(), Duration::ZERO);
        return Err(Refusal::IdentityChanged);
    }
    exclusive_rename(
        verified.container.as_raw_fd(),
        &record.entry,
        trash.trash_fd(),
        &entry,
    )
    .inspect_err(|refusal| {
        crate::phase_telemetry::add(refusal.counter(), Duration::ZERO);
    })?;
    row.pending = false;
    remove_container_if_empty(&record.pool, verified.container.as_raw_fd());
    Ok(TrashedScratch {
        trash_dir: trash.path().to_path_buf(),
        entry,
        row,
    })
}

/// The store refused the pending trash row.
pub(super) const STORE_FAILURE: MoveFailure = MoveFailure {
    step: MoveStep::TrashRecord,
    cause: "store",
};

/// The pool's trash, opened for a move, and its device.
pub(super) struct TrashForMove {
    pub(super) trash: crate::checkout_trash::TrashDir,
    pub(super) device: u64,
}

pub(super) fn open_trash_for_move(pool: &Path) -> Result<TrashForMove, Refusal> {
    let trash = crate::checkout_trash::open_trash_classified(pool).map_err(|error| {
        Refusal::Failed(MoveFailure {
            step: MoveStep::TrashOpen,
            cause: error.cause,
        })
    })?;
    #[allow(clippy::unnecessary_cast)]
    let device = fstat(trash.trash_fd())
        .map_err(|error| Refusal::Failed(MoveFailure::io(MoveStep::TrashOpen, &error)))?
        .st_dev as u64;
    Ok(TrashForMove { trash, device })
}
