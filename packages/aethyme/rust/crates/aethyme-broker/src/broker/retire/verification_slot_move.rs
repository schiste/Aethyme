//! Moving a verification slot found by path into the trash.

use super::*;

/// Whether `slot` lies under `temporary` (the system temporary directory's
/// slot fallback), comparing resolved paths where they resolve.
/// [`Broker::trash_verification_slot`] over a store handle, so a caller
/// that lends the broker's store elsewhere (the gates, while they hand a slot
/// back) can still trash a slot.
pub(crate) fn trash_verification_slot_in(
    repo: &GitRepo,
    common_dir: Result<PathBuf, String>,
    store: &crate::BrokerStore,
    slot: &Path,
    session_id: i64,
    temporary_root: &Path,
) -> bool {
    let _span = crate::phase_telemetry::span("verification_slot_trash");
    // A slot placed in the system temporary directory's fallback
    // (`<temp>/aethyme-run/`, used when no worktree root can hold it)
    // keeps Git's removal: a reboot or the system cleaner can empty that
    // directory, trash and all.
    if slot_is_under_temporary_root(slot, temporary_root) {
        crate::phase_telemetry::add(
            "verification_slot_trash_skipped_temporary",
            std::time::Duration::ZERO,
        );
        return false;
    }
    let Some(pool) = slot.parent() else {
        crate::phase_telemetry::add(
            "verification_slot_trash_fell_back_to_git",
            std::time::Duration::ZERO,
        );
        return false;
    };
    let moved = common_dir.and_then(|common_dir| {
        crate::checkout_trash::move_verification_worktree_to_trash(
            repo,
            &common_dir,
            pool,
            slot,
            session_id,
            &mut |trash_dir, entry, row| record_checkout_trash_row_in(store, trash_dir, entry, row),
        )
    });
    match moved {
        Ok(trashed) => {
            crate::warn_unrecorded(
                "confirm a verification slot's trash entry",
                record_checkout_trash_row_in(
                    store,
                    &trashed.trash_dir,
                    &trashed.entry,
                    trashed.row,
                ),
            );
            request_checkout_retirement_run_in(store);
            crate::phase_telemetry::add("verification_slot_trashed", std::time::Duration::ZERO);
            true
        }
        Err(_) => {
            crate::phase_telemetry::add(
                "verification_slot_trash_fell_back_to_git",
                std::time::Duration::ZERO,
            );
            false
        }
    }
}

pub(super) fn slot_is_under_temporary_root(slot: &Path, temporary: &Path) -> bool {
    let resolve = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let temporary = resolve(temporary);
    let slot = slot
        .parent()
        .map(|parent| resolve(parent).join(slot.file_name().unwrap_or_default()))
        .unwrap_or_else(|| slot.to_path_buf());
    slot.starts_with(&temporary)
}
