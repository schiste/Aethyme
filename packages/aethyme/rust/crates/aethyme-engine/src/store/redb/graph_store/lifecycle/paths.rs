//! Creating and verifying the schema.

use super::*;

impl GraphStore {
    /// Path to the DB file on disk.
    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.db_path
    }

    /// Public graph-store path consumed by query commands and verification.
    pub fn final_path(repo_root: &Path) -> PathBuf {
        repo_root.join(".aethyme").join(DB_FILE_NAME)
    }

    /// Private staging path used by disposable-fast rebuilds.
    pub fn staging_path(repo_root: &Path) -> PathBuf {
        repo_root.join(".aethyme").join(STAGING_DB_FILE_NAME)
    }

    /// Borrow the underlying redb `Database` — used by the build session and
    /// query primitives that land in 3.2–3.4.
    #[allow(dead_code)]
    pub(crate) fn db(&self) -> &Database {
        &self.db
    }
}
