//! Creating and verifying the schema.

use super::*;

impl GraphStore {
    /// Open or create the graph store for a repository. Verifies / writes the
    /// schema version sentinel and ensures every table exists so downstream
    /// reads on a fresh DB don't trip on `TableDoesNotExist`.
    pub fn open(repo_root: &Path) -> Result<Self, GraphStoreError> {
        Self::open_path(Self::final_path(repo_root))
    }

    /// Open an existing graph store for read-only queries.
    ///
    /// This is intentionally stricter than `open()`: it will not create
    /// `.aethyme/` or initialize an empty DB. Query commands should fail with
    /// a clear error if the materialized store has not been built yet.
    pub fn open_read_only(repo_root: &Path) -> Result<ReadOnlyGraphStore, GraphStoreError> {
        let _span = crate::phase_spans::span("graph_store_open");
        ReadOnlyGraphStore::open(repo_root)
    }

    /// Detect an existing redb file that the current engine cannot open
    /// because it was written by an older redb file format. Used by the index
    /// CLI to print an explicit regeneration notice before deleting the local
    /// materialized store.
    pub fn detect_incompatible_file_format(repo_root: &Path) -> Option<IncompatibleGraphStore> {
        let db_path = repo_root.join(".aethyme").join(DB_FILE_NAME);
        if !db_path.exists() {
            return None;
        }
        match Database::open(&db_path) {
            Err(redb::DatabaseError::UpgradeRequired(found)) => Some(IncompatibleGraphStore {
                path: db_path,
                found_redb_format: found,
            }),
            _ => None,
        }
    }

    pub(in crate::store::redb::graph_store) fn open_path(
        db_path: PathBuf,
    ) -> Result<Self, GraphStoreError> {
        if let Some(dir) = db_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let db = open_or_create_database(&db_path)?;
        ensure_schema(&db)?;
        Ok(Self { db, db_path })
    }
}
