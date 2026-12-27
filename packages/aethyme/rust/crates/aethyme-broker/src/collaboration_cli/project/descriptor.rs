//! Writing the project descriptor.

use super::*;

pub(super) fn write_descriptor(worktree: &Path, bytes: &[u8]) -> Result<PathBuf, Failure> {
    let directory = worktree.join(".aethyme");
    let metadata = std::fs::symlink_metadata(&directory)
        .map_err(|error| Failure::domain("io", format!("{}: {error}", directory.display())))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(Failure::refused(
            "symlinked_config",
            format!("{} must be a real directory", directory.display()),
            "replace the symlink with a real .aethyme directory",
        ));
    }
    let path = worktree.join(PROJECT_DESCRIPTOR_PATH);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let mut file = options.open(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            Failure::refused(
                "descriptor_exists",
                format!(
                    "{} already exists; project enroll never replaces it",
                    path.display()
                ),
                "inspect and explicitly remove or move the existing descriptor before enrolling",
            )
        } else {
            Failure::domain("io", format!("{}: {error}", path.display()))
        }
    })?;
    use std::io::Write;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| Failure::domain("io", format!("{}: {error}", path.display())))?;
    std::fs::File::open(&directory)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| Failure::domain("io", format!("{}: {error}", directory.display())))?;
    Ok(path)
}

pub(super) fn bind(main_root: &Path, worktree: &Path, rest: &[&str]) -> Result<Output, Failure> {
    bind_with_root(main_root, worktree, rest, None)
}
