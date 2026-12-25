//! The change time of a file.

use super::*;

#[cfg(unix)]
pub(super) fn change_time(metadata: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    (metadata.ctime() as u64)
        .wrapping_mul(1_000_000_000)
        .wrapping_add(metadata.ctime_nsec() as u64)
}

#[cfg(not(unix))]
pub(super) fn change_time(_metadata: &std::fs::Metadata) -> u64 {
    0
}
