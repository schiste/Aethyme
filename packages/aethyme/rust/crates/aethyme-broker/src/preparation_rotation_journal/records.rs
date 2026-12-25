//! The records the journal returns.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JournalDebt {
    /// `None` means the stored repository key is malformed. Its bounded raw
    /// sort key is still returned so one corrupt row cannot starve later rows.
    pub(crate) repository: Option<String>,
    pub(crate) sort_key: Vec<u8>,
    pub(crate) payload_valid: bool,
    /// Serialized directory identity for the staged replacement. `None` is
    /// retained for migrated v2 rows that predate inode-reuse-safe staging.
    pub(crate) fresh_store_identity: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadedDebt {
    pub(crate) payload: Vec<u8>,
    pub(crate) protocol_version: u8,
    pub(crate) fresh_store_identity: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JournalPage {
    pub(crate) generation: u64,
    pub(crate) entries: Vec<JournalDebt>,
    /// The keyset reached its current end. Completion still requires an
    /// explicit acknowledgement after the caller's full inventory succeeds.
    pub(crate) lap_exhausted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JournalProbe {
    NoDebt,
    Pending,
    Unknown,
}

pub(super) struct RotationRootRow {
    pub(super) root_identity: Vec<u8>,
    pub(super) generation: i64,
    pub(super) completed_generation: i64,
    pub(super) lap_generation: i64,
    pub(super) cursor: Option<Vec<u8>>,
    pub(super) lap_incomplete: i64,
    pub(super) lap_state: i64,
}
