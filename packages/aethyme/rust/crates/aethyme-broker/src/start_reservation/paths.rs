//! Where reservation files live.

use super::*;

pub(super) fn reservations_directory(main_root: &Path) -> io::Result<PathBuf> {
    let directory =
        crate::file_lock::repository_run_directory(main_root)?.join(START_RESERVATIONS_DIR);
    match std::fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(directory),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "start reservation path is not a real directory: {}",
                directory.display()
            ),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match std::fs::create_dir(&directory) {
                Ok(()) => Ok(directory),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(directory),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

/// The reservations directory only if it already exists; readers never create
/// it.
pub(super) fn existing_reservations_directory(main_root: &Path) -> Option<PathBuf> {
    let directory = main_root
        .canonicalize()
        .ok()?
        .join(".aethyme/run")
        .join(START_RESERVATIONS_DIR);
    std::fs::symlink_metadata(&directory)
        .ok()
        .filter(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
        .map(|_| directory)
}

pub(super) fn reservation_path(directory: &Path, slug: &str) -> PathBuf {
    directory.join(format!("{slug}{RESERVATION_SUFFIX}"))
}
