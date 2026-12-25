//! The record written before the lock is removed.

use super::*;

#[derive(Serialize)]
pub(super) struct RecoveryRecord<'a> {
    pub(super) schema_version: u32,
    pub(super) phase: &'static str,
    pub(super) confirmation_sha256: &'a str,
    pub(super) repository_root: String,
    pub(super) target: &'a str,
    pub(super) binding: &'a PlanBinding,
    pub(super) target_unlinked: bool,
    pub(super) objects_directory_synced: bool,
}

pub(super) fn ensure_recovery_directory(repository_root: &Path) -> Result<PathBuf, String> {
    let metadata_directory = repository_root.join(".aethyme");
    let metadata = fs::symlink_metadata(&metadata_directory)
        .map_err(|error| format!("cannot inspect {}: {error}", metadata_directory.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(".aethyme is not a real directory".into());
    }
    let canonical_metadata = fs::canonicalize(&metadata_directory)
        .map_err(|error| format!("cannot canonicalize .aethyme: {error}"))?;
    if canonical_metadata != metadata_directory {
        return Err(".aethyme resolves through a different directory".into());
    }

    let recovery = metadata_directory.join(RECOVERY_DIRECTORY);
    match fs::create_dir(&recovery) {
        Ok(()) => {
            File::open(&metadata_directory)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| {
                    format!("cannot sync .aethyme after creating recovery directory: {error}")
                })?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(format!("cannot create recovery directory: {error}")),
    }
    let metadata = fs::symlink_metadata(&recovery)
        .map_err(|error| format!("cannot inspect recovery directory: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("the recovery path is not a real directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != effective_uid() {
            return Err("the recovery directory is not owned by the current effective user".into());
        }
        if metadata.mode() & 0o022 != 0 {
            return Err("the recovery directory is group- or world-writable".into());
        }
    }
    let canonical = fs::canonicalize(&recovery)
        .map_err(|error| format!("cannot canonicalize recovery directory: {error}"))?;
    if canonical != recovery {
        return Err("the recovery directory resolves through a different path".into());
    }
    Ok(recovery)
}
