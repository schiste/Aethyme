//! The staged log and its progress.

use super::*;

/// The retained rows of a log's whole lines, written (unlocked) to the
/// trim's temporary and synced.
pub(in super::super) struct StagedLog {
    pub(super) temporary: tempfile::NamedTempFile,
    /// The log staging read, held open until the trim ends so its inode
    /// cannot be freed and reused by another file meanwhile.
    pub(super) _source: File,
    /// The log as staging opened it.
    pub(super) source: std::fs::Metadata,
    /// Bytes of the log staged: whole lines from its start.
    pub(super) staged_len: u64,
    /// Bytes of the temporary those lines kept.
    pub(super) staged_after: u64,
    pub(super) rows: RowCounts,
}

/// What staging produced, and the log offset it resumed from (0 when it
/// started from the first byte).
pub(in super::super) struct Staging {
    pub(in super::super) result: Result<StagedLog, UnattendedTrim>,
    pub(in super::super) resumed_from_bytes: u64,
}

/// Staging's position: what it has read and kept so far.
#[derive(Default)]
pub(super) struct StagingProgress {
    pub(super) staged_len: u64,
    pub(super) staged_after: u64,
    pub(super) rows: RowCounts,
    pub(super) newest: Option<i64>,
}
