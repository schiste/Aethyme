//! The identity of a shared file.

use super::*;

/// What must be unchanged for an earlier hash of a file to still hold.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct EntryIdentity {
    pub(super) dev: u64,
    pub(super) ino: u64,
    pub(super) len: u64,
    pub(super) mtime: i64,
    pub(super) mtime_ns: i64,
    pub(super) ctime: i64,
    pub(super) ctime_ns: i64,
}

impl EntryIdentity {
    #[cfg(unix)]
    pub(crate) fn of(metadata: &fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            len: metadata.len(),
            mtime: metadata.mtime(),
            mtime_ns: metadata.mtime_nsec(),
            ctime: metadata.ctime(),
            ctime_ns: metadata.ctime_nsec(),
        })
    }

    /// No strict identity here, so nothing is ever trusted unread.
    #[cfg(not(unix))]
    pub(crate) fn of(_metadata: &fs::Metadata) -> Option<Self> {
        None
    }

    pub(super) fn unchanged_for(&self, age: Duration, now_ms: i64) -> bool {
        let changed_ms = self
            .ctime
            .saturating_mul(1000)
            .saturating_add(self.ctime_ns / 1_000_000);
        now_ms.saturating_sub(changed_ms) >= millis(age)
    }
}
