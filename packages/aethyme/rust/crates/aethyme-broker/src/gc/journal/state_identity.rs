//! What identifies a GC state file and directory, and their errors.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct GcStateDirectoryIdentity {
    pub(in super::super) device: u64,
    pub(in super::super) inode: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct GcStateFileIdentity {
    pub(in super::super) device: u64,
    pub(in super::super) inode: u64,
}

pub(in super::super) struct GcStateFileSnapshot {
    pub(in super::super) bytes: Vec<u8>,
    pub(in super::super) identity: GcStateFileIdentity,
    pub(in super::super) file: std::fs::File,
}

#[cfg(unix)]
pub(in super::super) fn gc_state_file_link_count(metadata: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.nlink()
}

#[cfg(not(unix))]
pub(in super::super) fn gc_state_file_link_count(_metadata: &std::fs::Metadata) -> u64 {
    1
}

pub(in super::super) fn gc_archive_refusal(reason: impl Into<String>) -> BrokerOpError {
    BrokerOpError::GcJournalAbandonRefused {
        reason: reason.into(),
    }
}

pub(in super::super) fn gc_io(path: &Path, source: std::io::Error) -> BrokerOpError {
    crate::BrokerError::Io {
        path: path.to_path_buf(),
        source,
    }
    .into()
}
