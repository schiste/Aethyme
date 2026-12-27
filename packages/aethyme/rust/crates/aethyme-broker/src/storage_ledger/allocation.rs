//! The disk space one file takes.

use super::*;

#[cfg(unix)]
pub(crate) fn allocated(metadata: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
pub(crate) fn allocated(metadata: &fs::Metadata) -> u64 {
    metadata.len()
}
