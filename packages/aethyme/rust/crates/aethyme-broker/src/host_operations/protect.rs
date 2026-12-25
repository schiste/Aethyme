//! Private directories and I/O errors.

use super::*;

pub(super) fn create_private_directory(path: &Path) -> Result<(), HostOperationError> {
    std::fs::create_dir_all(path).map_err(|source| io_error(path, source))?;
    protect(path, true)
}

pub(super) fn protect(path: &Path, directory: bool) -> Result<(), HostOperationError> {
    crate::host_state::protect_host_state_path(path, directory)
        .map_err(|source| io_error(path, source))
}

pub(super) fn io_error(path: &Path, source: std::io::Error) -> HostOperationError {
    HostOperationError::Io {
        path: path.into(),
        source,
    }
}
