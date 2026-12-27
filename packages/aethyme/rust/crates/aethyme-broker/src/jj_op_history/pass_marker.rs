//! When the last pass ran, and the store directories.

use super::*;

impl Kind {
    pub(super) fn directory(self) -> &'static str {
        match self {
            Self::View => "views",
            Self::Operation => "operations",
        }
    }
}

pub(super) fn now_ms(now: SystemTime) -> u64 {
    now.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// When the last abandon started; `Err` when the marker exists but cannot
/// be read (treated as recent).
pub(super) fn read_marker(marker: &Path) -> Result<Option<u64>, ()> {
    if std::fs::symlink_metadata(marker).is_err() {
        return Ok(None);
    }
    read_bounded(marker)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| text.trim().parse().ok())
        .map(Some)
        .ok_or(())
}

pub(super) fn write_marker(marker: &Path, now: SystemTime) -> std::io::Result<()> {
    if let Some(parent) = marker.parent() {
        std::fs::create_dir_all(parent)?;
    }
    replace_file(marker, now_ms(now).to_string().as_bytes())
}
