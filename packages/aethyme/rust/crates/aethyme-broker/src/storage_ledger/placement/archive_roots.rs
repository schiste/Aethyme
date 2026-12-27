//! The record of storage roots that hold archives.

use super::*;

/// The storage roots recovery archives may be in: those recorded as having
/// received archives (`true`), then every other adopted root (`false`).
pub fn archive_storage_roots(host_state: &Path) -> Vec<(PathBuf, bool)> {
    let mut roots: Vec<(PathBuf, bool)> = recorded_archive_storage_roots(host_state)
        .into_iter()
        .map(|root| (root, true))
        .collect();
    for root in super::super::check::adopted_storage_roots(host_state) {
        if !roots.iter().any(|(known, _)| *known == root) {
            roots.push((root, false));
        }
    }
    roots
}

pub(super) fn recorded_archive_storage_roots(host_state: &Path) -> Vec<PathBuf> {
    fs::read(host_state.join(ARCHIVE_STORAGE_ROOTS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Record that `root` holds (or is about to hold) recovery archives, before
/// the first one is written or moved there (a no-op when known).
///
/// Durable before it returns: written aside, synced, renamed in and the
/// directory synced. Recorders in several processes are serialized by an
/// exclusive lock on `<host state>/storage-archive-roots.lock`, and each
/// re-reads the file under it, so none drops a root another just added.
pub fn record_archive_storage_root(host_state: &Path, root: &Path) -> io::Result<()> {
    if recorded_archive_storage_roots(host_state)
        .iter()
        .any(|known| known == root)
    {
        return Ok(());
    }
    let _span = crate::phase_telemetry::span("storage_placement_record_root");
    fs::create_dir_all(host_state)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(host_state.join(ARCHIVE_STORAGE_ROOTS_LOCK_FILE))?;
    lock.lock()?;
    let mut known = recorded_archive_storage_roots(host_state);
    if known.iter().any(|known| known == root) {
        return Ok(());
    }
    known.push(root.to_path_buf());
    let path = host_state.join(ARCHIVE_STORAGE_ROOTS_FILE);
    let mut temporary = tempfile::NamedTempFile::new_in(host_state)?;
    io::Write::write_all(
        &mut temporary,
        &serde_json::to_vec(&known).map_err(io::Error::other)?,
    )?;
    temporary.as_file().sync_all()?;
    temporary.persist(&path).map_err(|error| error.error)?;
    sync_directory(host_state)?;
    crate::phase_telemetry::add("storage_placement_root_recorded", Duration::ZERO);
    Ok(())
}

/// If `archive_root` is `<storage root>/recovery-archives/<key>` on an
/// adopted root, record that root (see [`record_archive_storage_root`]).
pub fn note_archive_root(host_state: &Path, archive_root: &Path) -> io::Result<()> {
    let Some(parent) = archive_root.parent() else {
        return Ok(());
    };
    let Some(root) = parent.parent() else {
        return Ok(());
    };
    if parent
        .file_name()
        .is_some_and(|name| name == RECOVERY_ARCHIVE_DIRECTORY)
        && root != host_state
        && root.join(STORAGE_ROOT_MARKER).is_file()
    {
        record_archive_storage_root(host_state, root)?;
    }
    Ok(())
}
