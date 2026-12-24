//! Creating and verifying the schema.

use super::*;

impl ReadOnlyGraphStore {
    /// Path to the DB file on disk.
    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.db_path
    }

    /// Borrow the underlying redb `ReadOnlyDatabase` for tests and future
    /// read-only query primitives.
    #[allow(dead_code)]
    pub(crate) fn db(&self) -> &ReadOnlyDatabase {
        &self.db
    }
}

/// Read the repository's current HEAD, or `None` outside a git checkout.
pub(super) fn current_head_commit(repo_root: &Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo_root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let head = String::from_utf8(output.stdout).ok()?;
    let head = head.trim();
    if head.is_empty() {
        None
    } else {
        Some(head.to_string())
    }
}
