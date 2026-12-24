//! Where markers live, and writing one.

use super::*;

impl ConsoleRuntimeMarker {
    pub(super) fn file_name(&self) -> String {
        format!("console-{}.json", self.marker_digest)
    }
}

pub(super) fn marker_directory(create: bool) -> io::Result<PathBuf> {
    let state = crate::host_state::default_host_state_dir().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "cannot find per-user state directory; set AETHYME_HOST_STATE_DIR",
        )
    })?;
    let directory = state.join(CONSOLE_MARKER_DIRECTORY);
    if create {
        fs::create_dir_all(&directory)?;
    }
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "console marker directory is not a regular directory: {}",
                    directory.display()
                ),
            ));
        }
        Ok(_) if create => crate::host_state::protect_host_state_path(&directory, true)?,
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound && !create => {}
        Err(error) => return Err(error),
    }
    Ok(directory)
}

/// Host-state directory in which a console publishes its marker.
pub fn console_marker_directory() -> io::Result<PathBuf> {
    marker_directory(false)
}

/// Publish one marker atomically. The filename and the embedded digest both
/// bind the document contents, so a consumer can reject a tampered marker.
pub fn write_console_marker(marker: &ConsoleRuntimeMarker) -> io::Result<PathBuf> {
    if !marker.is_content_addressed() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "refusing to publish a marker with an invalid content digest",
        ));
    }
    let directory = marker_directory(true)?;
    let path = directory.join(marker.file_name());
    let encoded = serde_json::to_vec_pretty(marker).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("cannot encode console marker: {error}"),
        )
    })?;
    let mut encoded_file = encoded.clone();
    encoded_file.push(b'\n');
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "console marker path is not a regular file: {}",
                    path.display()
                ),
            ));
        }
        if fs::read(&path)? == encoded_file {
            return Ok(path);
        }
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("console marker digest collision: {}", path.display()),
        ));
    }

    crate::atomic_file::with_synced_temporary(&path, &encoded_file, |temporary| {
        match fs::hard_link(temporary, &path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let metadata = fs::symlink_metadata(&path)?;
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!(
                            "console marker path is not a regular file: {}",
                            path.display()
                        ),
                    ));
                }
                if fs::read(&path)? == encoded_file {
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("console marker digest collision: {}", path.display()),
                    ));
                }
            }
            Err(error) => return Err(error),
        }
        Ok(path.clone())
    })
}
