//! Rotating and opening logs.

use super::{LogRetention, retention};
use std::fs::{self, File, OpenOptions};
use std::io::{self};
use std::path::{Path, PathBuf};

pub(super) fn rotated(path: &Path, generation: u32) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{generation}"));
    PathBuf::from(name)
}

/// Rotate `path` if it is over `retention.max_bytes`: `.1` becomes `.2` and
/// so on up to `keep`, the log becomes `.1`, and anything older is removed.
pub fn rotate_if_needed(path: &Path, retention: LogRetention) -> io::Result<()> {
    if !fs::metadata(path).is_ok_and(|m| m.len() > retention.max_bytes) {
        return Ok(());
    }
    // Generations beyond `keep` (a lowered setting) go first.
    let mut stale = retention.keep + 1;
    while rotated(path, stale).exists() {
        fs::remove_file(rotated(path, stale))?;
        stale += 1;
    }
    if retention.keep == 0 {
        return fs::remove_file(path);
    }
    for generation in (1..retention.keep).rev() {
        let from = rotated(path, generation);
        if from.exists() {
            fs::rename(&from, rotated(path, generation + 1))?;
        }
    }
    fs::rename(path, rotated(path, 1))
}

/// Open a log for appending, rotating it first if it is over the host's
/// retention. Both stdout and stderr of a child are pointed at the result.
pub fn open_for_append(path: &Path) -> io::Result<File> {
    open_for_append_with(path, retention())
}

/// [`open_for_append`] with an explicit retention.
pub fn open_for_append_with(path: &Path, retention: LogRetention) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        crate::host_state::protect_host_state_path(parent, true)?;
    }
    rotate_if_needed(path, retention)?;
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    crate::host_state::protect_host_state_path(path, false)?;
    Ok(file)
}
