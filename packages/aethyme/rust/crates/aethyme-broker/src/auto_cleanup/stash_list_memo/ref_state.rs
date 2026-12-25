//! The ref storage and file stamps the memo key is built from.

use super::*;

pub(super) enum RefBackend {
    Files,
    Reftable,
}

/// The ref storage of the repository at `common`; `None` when unknown.
pub(super) fn ref_backend(common: &Path) -> Option<RefBackend> {
    let config = std::fs::read_to_string(common.join("config")).ok()?;
    let declared = config.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("refstorage")
            .then(|| value.trim().to_ascii_lowercase())
    });
    let reftable_dir = common.join("reftable").is_dir();
    match declared.as_deref() {
        Some("reftable") => Some(RefBackend::Reftable),
        None if reftable_dir => Some(RefBackend::Reftable),
        None => Some(RefBackend::Files),
        Some("files") if !reftable_dir => Some(RefBackend::Files),
        Some(_) => None,
    }
}

#[cfg(unix)]
pub(super) fn stamp(metadata: &std::fs::Metadata) -> Option<(u64, u64, u64, i128)> {
    use std::os::unix::fs::MetadataExt;
    Some((
        metadata.dev(),
        metadata.ino(),
        metadata.size(),
        i128::from(metadata.mtime()) * 1_000_000_000 + i128::from(metadata.mtime_nsec()),
    ))
}

/// Without device and inode numbers the key is not proof: always a miss.
#[cfg(not(unix))]
pub(super) fn stamp(_: &std::fs::Metadata) -> Option<(u64, u64, u64, i128)> {
    None
}
