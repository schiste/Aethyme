//! Committing and rotating a session.

use super::*;

impl<'db> IndexSession<'db> {
    /// Commit all pending writes. Consumes the session.
    pub fn commit(mut self) -> Result<(), GraphStoreError> {
        let txn = self
            .txn
            .take()
            .expect("IndexSession invariant: txn present");
        txn.commit()?;
        Ok(())
    }

    /// Force a rotation now (commit current txn, open a fresh one). Useful at
    /// natural pipeline boundaries (e.g. between indexing passes).
    pub fn rotate(&mut self) -> Result<(), GraphStoreError> {
        let txn = self
            .txn
            .take()
            .expect("IndexSession invariant: txn present");
        txn.commit()?;
        let mut txn = self.db.begin_write()?;
        self.durability.apply(&mut txn)?;
        self.txn = Some(txn);
        self.ops_since_rotate = 0;
        self.bytes_since_rotate = 0;
        Ok(())
    }

    // Rotate policy rationale
    //
    // Returning `true` after an insert triggers commit + fresh transaction.
    // Returning `false` keeps batching.
    //
    // GraphStore sees many small writes (one node = one row, one edge = two
    // adjacency rows). On MediaWiki the ballpark is ~25k files + ~80k
    // functions + ~10k classes + ~1M edges = O(1M) ops. Per-op payload is
    // small (tens to a few hundred bytes).
    //
    // V1 uses the hybrid policy because neither single counter is sufficient:
    // ops bound fsync latency on tiny-row workloads, while bytes bound dirty
    // page growth when payloads get larger. The current constants are
    // ROTATE_EVERY_OPS = 4096 and ROTATE_EVERY_BYTES = 8 MiB. On a MediaWiki-
    // scale run with about 1M logical ops, the ops threshold yields roughly
    // 244 commits, which was acceptable in the initial profile runs. Tune the
    // constants only from measured index profiles, not from eval-score pressure.
    //
    // Constraints to respect:
    //   - `ops_since_rotate` and `bytes_since_rotate` reset on rotate.
    //   - returning `true` is ALWAYS safe (just slower); returning `false`
    //     too aggressively risks unbounded memory growth on big repos.
    pub(in crate::store::redb::graph_store) fn should_rotate(&self) -> bool {
        self.ops_since_rotate >= ROTATE_EVERY_OPS || self.bytes_since_rotate >= ROTATE_EVERY_BYTES
    }
}
