//! Private directories for execution runs.

use super::*;

pub(super) fn private_directory(path: &Path) -> Result<(), ResourceError> {
    if !path.is_absolute() {
        return Err(ResourceError::Stale);
    }
    std::fs::create_dir_all(path)?;
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(ResourceError::Stale);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(ResourceError::Deferred(
                "resource directory must be private".into(),
            ));
        }
    }
    Ok(())
}

pub(super) fn create_private_directory(path: &Path) -> Result<(), ResourceError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut b = std::fs::DirBuilder::new();
        b.mode(0o700);
        match b.create(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        };
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(path)?;
    private_directory(path)
}

pub(super) fn safe_run(run: &str) -> bool {
    run.len() == 64
        && run
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
