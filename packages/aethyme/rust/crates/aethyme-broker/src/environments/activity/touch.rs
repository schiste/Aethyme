//! The per-environment activity file and its directory.

use super::ACTIVITY_FILE;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn env_dir(root: &Path, env_id: &str) -> Option<PathBuf> {
    super::super::logs::environment_directory(root, env_id)
}

/// Record activity now. Creates the marker file on first use.
pub fn touch(root: &Path, env_id: &str) -> std::io::Result<()> {
    let directory = env_dir(root, env_id).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "not an environment id")
    })?;
    fs::create_dir_all(&directory)?;
    let path = directory.join(ACTIVITY_FILE);
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    file.set_modified(SystemTime::now())
}

/// Milliseconds since the epoch of the last touch, if any.
pub fn last_touch_ms(root: &Path, env_id: &str) -> Option<i64> {
    let path = env_dir(root, env_id)?.join(ACTIVITY_FILE);
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as i64)
}
