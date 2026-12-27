//! The steps of one move into the trash.

use super::*;

pub(super) fn move_worktree_to_trash_as(
    repo: &crate::git::GitRepo,
    common_dir: &Path,
    pool: &Path,
    worktree: &Path,
    session_id: i64,
    kind: TrashMove,
    record_pending: &mut dyn FnMut(&Path, &str, TrashRow) -> Result<(), String>,
) -> Result<TrashedCheckout, String> {
    let verification = kind == TrashMove::Verification;
    let _span = crate::phase_telemetry::span("checkout_trash_move");
    if worktree.parent() != Some(pool) {
        return Err(format!(
            "{} is not directly inside the pool {}",
            worktree.display(),
            pool.display()
        ));
    }
    let name = worktree
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{} has no usable name", worktree.display()))?
        .to_owned();
    if let Ok(main_root) = repo.main_root() {
        crate::start_reservation::refuse_if_start_in_progress(&main_root, worktree)?;
    }
    let admin = if kind == TrashMove::Orphan {
        None
    } else {
        Some(registration_of(repo, common_dir, worktree)?)
    };
    if let Some(admin) = &admin {
        match std::fs::read_to_string(admin.join("locked")) {
            Ok(reason) if reason.trim() == crate::git::BROKER_WORKTREE_LOCK_REASON => {}
            Ok(reason) => {
                return Err(format!(
                    "the worktree is locked ({}); its lock is somebody else's protection",
                    reason.trim()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot read the worktree lock: {error}")),
        }
    }
    let trash = open_trash(pool)?;
    let source = fstatat_nofollow(trash.pool.as_raw_fd(), &name)
        .map_err(|error| format!("cannot inspect the checkout: {error}"))?;
    if !is_directory(&source) {
        return Err(format!("{} is not a real directory", worktree.display()));
    }
    // Environments bound to the checkout are destroyed first (their hooks
    // live in it): a failure keeps everything where it is, and once the
    // rename succeeds nothing ever moves the entry back into the pool.
    let mut environments_pending = false;
    if let Err(reason) = destroy_environments(worktree) {
        if verification || !ENVIRONMENTS_BEST_EFFORT.with(std::cell::Cell::get) {
            return Err(format!(
                "environments bound to the checkout could not be destroyed: {reason}"
            ));
        }
        crate::phase_telemetry::add("checkout_trash_environments_pending", Duration::ZERO);
        environments_pending = true;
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
        stripped: verification,
        scratch: false,
        verification,
        identity_mismatch: None,
        environments_pending,
    };
    record_pending(&trash.path, &entry, row)?;
    rename_noreplace(
        trash.pool.as_raw_fd(),
        &name,
        trash.trash.as_raw_fd(),
        &entry,
    )
    .map_err(|error| format!("cannot move the checkout into the trash: {error}"))?;
    crate::phase_telemetry::add("checkout_trashed", Duration::ZERO);
    crate::git::forget_cached_worktree_registration(worktree);
    let registration_removed = match &admin {
        // An orphan has none to remove.
        None => true,
        Some(admin) => match std::fs::remove_dir_all(admin) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => {
                crate::phase_telemetry::add("checkout_trash_registration_left", Duration::ZERO);
                false
            }
        },
    };
    row.pending = false;
    Ok(TrashedCheckout {
        trash_dir: trash.path.clone(),
        entry,
        row,
        registration_removed,
    })
}
