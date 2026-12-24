//! The journal that makes an apply resumable.

use super::*;

pub(super) fn save(path: &Path, journal: &Journal) -> Result<(), String> {
    let bytes = serde_json::to_vec(journal).map_err(|e| e.to_string())?;
    crate::atomic_file::with_synced_temporary(path, &bytes, |temporary| {
        std::fs::rename(temporary, path)
    })
    .map_err(|e| format!("cannot persist issue-set journal: {e}"))?;
    #[cfg(unix)]
    std::fs::File::open(path.parent().ok_or("journal has no parent")?)
        .and_then(|directory| directory.sync_all())
        .map_err(|e| format!("cannot sync issue-set journal directory: {e}"))?;
    Ok(())
}

pub(super) fn open_journal(
    manifest: &ValidatedManifest,
    run_dir: &Path,
    repository: &str,
) -> Result<
    (
        Journal,
        std::path::PathBuf,
        crate::file_lock::ExclusiveFileLock,
    ),
    String,
> {
    let parts: Vec<_> = repository.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || matches!(*part, "." | "..")
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
    {
        return Err("invalid repository; expected owner/name".into());
    }
    let repository = repository.to_ascii_lowercase();
    std::fs::create_dir_all(run_dir)
        .map_err(|e| format!("cannot create journal directory: {e}"))?;
    let digest = format!(
        "{:x}",
        Sha256::digest(format!("{repository}\0{}", manifest.manifest.set_id))
    );
    let journal_path = run_dir.join(format!("issue-set-{digest}.json"));
    let lock_path = run_dir.join(format!("issue-set-{digest}.lock"));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|e| format!("cannot open issue-set lock: {e}"))?;
    let lock = crate::file_lock::ExclusiveFileLock::acquire(file)
        .map_err(|e| format!("cannot lock issue set: {e}"))?;
    let journal: Journal = match std::fs::read(&journal_path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| format!("invalid issue-set journal: {e}"))?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Journal {
            repository: repository.clone(),
            set_id: manifest.manifest.set_id.clone(),
            ..Journal::default()
        },
        Err(error) => return Err(format!("cannot read issue-set journal: {error}")),
    };
    if journal.repository != repository || journal.set_id != manifest.manifest.set_id {
        return Err("issue-set journal target does not match the requested set".into());
    }
    Ok((journal, journal_path, lock))
}
