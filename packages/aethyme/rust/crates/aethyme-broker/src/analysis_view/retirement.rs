//! Retiring views and publishing the current one.

use super::*;

pub(super) fn archive_use(
    store: &CollaborationStore,
) -> Result<crate::collaboration_gc::ArchiveUse, ViewError> {
    crate::collaboration_gc::archive_use(store).map_err(|source| ViewError::Io {
        path: crate::collaboration_gc::lock_path(store),
        source,
    })
}

pub(super) fn is_retired(view_dir: &Path) -> Result<bool, ViewError> {
    let path = view_dir.join("RETIRED");
    match std::fs::symlink_metadata(&path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(ViewError::Io { path, source }),
    }
}

fn remove_retired(view_dir: &Path) -> Result<(), ViewError> {
    let path = view_dir.join("RETIRED");
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ViewError::Io { path, source }),
    }
}

pub(super) fn publish_current(
    store: &CollaborationStore,
    view_dir: &Path,
    generation: u64,
) -> Result<(), ViewError> {
    let _archive = archive_use(store)?;
    let _lifecycle = lock_lifecycle(view_dir)?;
    let pointer = view_dir.join("CURRENT.tmp");
    write_synced(&pointer, format!("gen-{generation}\n").as_bytes())?;
    std::fs::rename(&pointer, view_dir.join("CURRENT")).map_err(io(&pointer))?;
    sync_dir(view_dir)?;
    // Revive only after a successful new generation is current. If anything
    // before this point fails, a retired view remains retired.
    remove_retired(view_dir)?;
    sync_dir(view_dir)
}
