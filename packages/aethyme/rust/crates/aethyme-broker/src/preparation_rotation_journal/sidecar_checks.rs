//! The database sidecar files.

use super::*;

pub(super) fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

pub(super) fn has_rollback_journal(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(sidecar_path(path, "-journal")) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn require_sidecar_absent(path: &Path, suffix: &str) -> io::Result<()> {
    match std::fs::symlink_metadata(sidecar_path(path, suffix)) {
        Ok(_) => Err(invalid_data("unexpected rotation journal SQLite sidecar")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) fn validate_sqlite_sidecars(
    path: &Path,
    allow_rollback_journal: bool,
) -> io::Result<()> {
    let rollback = sidecar_path(path, "-journal");
    match std::fs::symlink_metadata(&rollback) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
        Ok(metadata) => {
            if !allow_rollback_journal
                || metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.nlink() != 1
                || metadata.uid() != effective_uid()
                || metadata.mode() & 0o077 != 0
                || metadata.len() > MAX_ROLLBACK_JOURNAL_BYTES
            {
                return Err(invalid_data(
                    "rotation journal rollback sidecar identity or size is unsafe",
                ));
            }
        }
    }
    require_sidecar_absent(path, "-wal")?;
    require_sidecar_absent(path, "-shm")
}
