//! One file of a snapshot.

use super::*;

impl SourceEntry {
    /// Build an entry from the file's raw bytes.
    pub fn from_content(path: impl Into<Vec<u8>>, kind: EntryKind, content: &[u8]) -> Self {
        Self::from_content_digest(path, kind, Sha256::digest(content).into())
    }

    /// Build an entry from a SHA-256 the caller already computed, for callers
    /// that stream large files instead of holding them in memory.
    pub fn from_content_digest(
        path: impl Into<Vec<u8>>,
        kind: EntryKind,
        content_sha256: [u8; 32],
    ) -> Self {
        Self {
            path: path.into(),
            kind,
            content_sha256,
        }
    }
}
