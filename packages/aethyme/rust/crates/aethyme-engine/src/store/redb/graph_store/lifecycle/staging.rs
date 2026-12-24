//! Creating and verifying the schema.

use super::*;

impl GraphStore {
    /// Drop all data and re-apply the schema. Mirrors the SurrealDB version's
    /// `reset()`, used at the start of every full index pass. Implemented as
    /// "delete the file, recreate it" — cheaper and simpler than range-deleting
    /// every table.
    pub fn reset(repo_root: &Path) -> Result<Self, GraphStoreError> {
        let staging_path = Self::staging_path(repo_root);
        if staging_path.exists() {
            std::fs::remove_file(&staging_path)?;
        }
        let db_path = Self::final_path(repo_root);
        if db_path.exists() {
            std::fs::remove_file(&db_path)?;
        }
        Self::open(repo_root)
    }

    /// Reset the disposable staging store without touching the public store.
    pub fn reset_staging(repo_root: &Path) -> Result<Self, GraphStoreError> {
        let db_path = Self::staging_path(repo_root);
        if db_path.exists() {
            std::fs::remove_file(&db_path)?;
        }
        Self::open_path(db_path)
    }

    /// Publish a fully-built staging store over the public graph-store path.
    pub fn publish_staging(repo_root: &Path) -> Result<(), GraphStoreError> {
        let staging_path = Self::staging_path(repo_root);
        let final_path = Self::final_path(repo_root);
        match std::fs::rename(&staging_path, &final_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && final_path.exists() => {
                std::fs::remove_file(&final_path)?;
                std::fs::rename(&staging_path, &final_path)?;
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }
}
