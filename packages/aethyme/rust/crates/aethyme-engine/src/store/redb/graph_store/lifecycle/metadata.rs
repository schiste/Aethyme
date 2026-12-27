//! Creating and verifying the schema.

use super::*;

impl GraphStore {
    /// Write repo-level metadata (root_path, commit, indexed_at, file_count,
    /// languages). Called once at the end of an index pass — uses its own
    /// short-lived transaction rather than going through IndexSession.
    pub fn set_repo_metadata(&self, meta: &RepoMetadata) -> Result<(), GraphStoreError> {
        let bytes = bincode::serialize(meta)?;
        let txn = self.db.begin_write()?;
        {
            let mut t = txn.open_table(META)?;
            t.insert(META_KEY_REPO_METADATA, bytes.as_slice())?;
        }
        txn.commit()?;
        Ok(())
    }

    /// Read previously-written repo metadata, if any.
    pub fn repo_metadata(&self) -> Result<Option<RepoMetadata>, GraphStoreError> {
        repo_metadata_from(&self.db)
    }
}
