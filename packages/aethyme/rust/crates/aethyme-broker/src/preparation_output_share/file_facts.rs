//! Links and allocated bytes.

use super::*;

#[cfg(unix)]
pub(super) fn link_count(metadata: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.nlink()
}

#[cfg(not(unix))]
pub(super) fn link_count(_metadata: &fs::Metadata) -> u64 {
    1
}

#[cfg(unix)]
pub(super) fn allocated_bytes(metadata: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
pub(super) fn allocated_bytes(metadata: &fs::Metadata) -> u64 {
    metadata.len()
}
