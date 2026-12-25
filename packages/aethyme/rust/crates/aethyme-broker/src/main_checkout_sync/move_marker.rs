//! The marker that records a move in progress.

use super::*;

pub(crate) fn marker_path(main_root: &Path) -> std::path::PathBuf {
    main_root.join(".aethyme/run").join(MARKER_FILE)
}

pub(crate) fn read_marker(main_root: &Path) -> Result<Option<MoveMarker>, String> {
    match std::fs::read_to_string(marker_path(main_root)) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!("unreadable move marker: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("unreadable move marker: {error}")),
    }
}

/// Create the marker; `Ok(false)` when one already exists.
pub(super) fn write_marker_new(main_root: &Path, marker: &MoveMarker) -> std::io::Result<bool> {
    use std::io::Write as _;
    let directory = crate::file_lock::repository_run_directory(main_root)?;
    let text = serde_json::to_vec(marker).map_err(std::io::Error::other)?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join(MARKER_FILE))
    {
        Ok(mut file) => {
            file.write_all(&text)?;
            file.sync_all()?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn clear_marker(main_root: &Path) {
    std::fs::remove_file(marker_path(main_root)).ok();
}
