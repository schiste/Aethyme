//! Reading one entry.

use super::*;

impl SourceEntry {
    pub fn path(&self) -> &[u8] {
        &self.path
    }

    pub fn kind(&self) -> EntryKind {
        self.kind
    }

    pub fn content_sha256(&self) -> &[u8; 32] {
        &self.content_sha256
    }
}
