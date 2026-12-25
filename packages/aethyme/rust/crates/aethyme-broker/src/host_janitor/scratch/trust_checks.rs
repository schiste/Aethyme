//! Whether a directory can be trusted.

use super::*;

/// Why the directory `metadata` describes (from `symlink_metadata`) may not
/// be trusted as one `owner_uid` alone controls, if it may not.
pub fn directory_distrust(metadata: &std::fs::Metadata, owner_uid: u32) -> Option<&'static str> {
    use std::os::unix::fs::MetadataExt;
    if metadata.file_type().is_symlink() {
        Some("symlink")
    } else if !metadata.is_dir() {
        Some("not_a_directory")
    } else if metadata.uid() != owner_uid {
        Some("foreign_owner")
    } else if metadata.mode() & 0o022 != 0 {
        Some("group_or_world_writable")
    } else {
        None
    }
}

/// Why `path` may not be trusted as a directory `owner_uid` alone controls,
/// if it may not; `missing` when it does not exist (or cannot be read).
pub fn untrusted_directory(path: &Path, owner_uid: u32) -> Option<&'static str> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => directory_distrust(&metadata, owner_uid),
        Err(_) => Some("missing"),
    }
}

/// The skip reason recorded for an untrusted directory.
pub fn untrusted_reason(reason: &str) -> String {
    format!("untrusted_directory ({reason})")
}
