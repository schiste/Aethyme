//! Locking and saving the run journal.

use super::*;

pub(super) fn lock(root: &Path, run: &str) -> Result<File, ResourceError> {
    if !safe_run(run) {
        return Err(ResourceError::Stale);
    }
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(root.join(format!("{run}.lock")))?;
    file.try_lock().map_err(|_| {
        ResourceError::Deferred("execution reader or cleanup owner is active".into())
    })?;
    Ok(file)
}

pub(super) fn save(root: &Path, journal: &Journal) -> Result<(), ResourceError> {
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    temporary.write_all(&serde_json::to_vec(journal)?)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(root.join(format!("{}.json", journal.run)))
        .map_err(|e| e.error)?;
    File::open(root)?.sync_all()?;
    Ok(())
}
