//! Modification times of the store and its fragments.

use super::*;

/// The commit the graph store was materialized from.
///
/// Recorded in the store's `RepoMetadata` at publish time and read back
/// through the read-only handle. `None` means the store predates this
/// field or is unreadable, which is reported as unknown freshness rather
/// than assumed fresh.
pub(in crate::explore) fn read_store_commit(store_path: &Path) -> Option<String> {
    if !store_path.is_file() {
        return None;
    }
    let store = GraphStore::open_read_only(store_path.parent()?).ok()?;
    store.repo_metadata().ok()??.commit_hash
}

/// The repository's current HEAD, or `None` outside a git checkout or
/// when git is unavailable.
pub(in crate::explore) fn read_head_commit(repo: &Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let head = String::from_utf8(output.stdout).ok()?;
    let head = head.trim();
    if head.is_empty() {
        return None;
    }
    Some(head.to_string())
}
