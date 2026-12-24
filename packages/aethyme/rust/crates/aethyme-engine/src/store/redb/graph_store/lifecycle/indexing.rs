//! Creating and verifying the schema.

use super::*;

impl GraphStore {
    /// Compact the underlying redb file after all write transactions have
    /// committed. Returns whether redb moved pages during compaction.
    pub fn compact(&mut self) -> Result<bool, GraphStoreError> {
        Ok(self.db.compact()?)
    }

    /// Open a Variant-B index session. The session holds one open
    /// `WriteTransaction` and rotates it periodically based on
    /// `IndexSession::should_rotate`. Drop without `commit()` aborts.
    pub fn begin_index(&self) -> Result<IndexSession<'_>, GraphStoreError> {
        self.begin_index_with_durability(IndexDurability::Immediate)
    }

    /// Open an index session with an explicit redb durability policy.
    pub fn begin_index_with_durability(
        &self,
        durability: IndexDurability,
    ) -> Result<IndexSession<'_>, GraphStoreError> {
        let mut txn = self.db.begin_write()?;
        durability.apply(&mut txn)?;
        Ok(IndexSession {
            db: &self.db,
            txn: Some(txn),
            durability,
            ops_since_rotate: 0,
            bytes_since_rotate: 0,
        })
    }
}
