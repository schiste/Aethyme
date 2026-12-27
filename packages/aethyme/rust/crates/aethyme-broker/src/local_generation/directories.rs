//! Private directories and generation paths.

use super::*;

pub(super) fn directory(store: &CollaborationStore, generation: &RecordId) -> PathBuf {
    store.project_dir().join("generations").join(
        generation
            .as_str()
            .strip_prefix("sha256:")
            .expect("RecordId digest"),
    )
}

pub(crate) fn check_private_directory(path: &Path) -> Result<(), GenerationError> {
    let m = std::fs::symlink_metadata(path)?;
    if !m.is_dir() || m.file_type().is_symlink() || path.canonicalize()? != path {
        return Err(GenerationError::Incomplete);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid takes no pointers and only reads the process identity.
        let uid = unsafe { libc::geteuid() };
        if m.mode() & 0o077 != 0 || m.uid() != uid {
            return Err(invalid("generation directory ownership or permissions"));
        }
    }
    Ok(())
}

pub(crate) fn private_directory(path: &Path) -> Result<(), GenerationError> {
    match std::fs::create_dir(path) {
        Ok(()) => crate::host_state::protect_host_state_path(path, true)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    check_private_directory(path)
}

pub(super) fn check_generation_path(
    store: &CollaborationStore,
    generation: &RecordId,
) -> Result<(), GenerationError> {
    check_private_directory(&store.project_dir().join("generations"))?;
    check_private_directory(&directory(store, generation))
}
