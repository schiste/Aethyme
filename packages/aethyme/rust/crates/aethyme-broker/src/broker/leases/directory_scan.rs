//! Scanning the broker-owned worktree roots for directories.

use super::*;

pub(super) fn collect_worktree_directory_entries<I>(
    entries: I,
    observed: &mut Vec<crate::worktree_reconcile::ObservedDirectory>,
    deadline: Option<std::time::Instant>,
) -> WorktreeDirectoryScan
where
    I: IntoIterator<Item = std::io::Result<std::fs::DirEntry>>,
{
    let mut complete = true;
    for entry in entries {
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return WorktreeDirectoryScan::DeadlineReached;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                // `read_dir` may open successfully and then fail for one
                // entry. Preserve what was observed, but never call that a
                // complete inventory.
                complete = false;
                continue;
            }
        };
        if is_worktree_root_infrastructure(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => {
                // A listed path can disappear or become unreadable before its
                // type is checked; it is not safe to treat that as a
                // confirmed non-directory.
                complete = false;
                continue;
            }
        };
        if !metadata.is_dir() {
            continue;
        }
        // A retired checkout's tombstone is not a directory to account for:
        // its session is recorded and its work saved.
        if super::super::tombstone::is_checkout_tombstone(&path) {
            crate::phase_telemetry::add(
                "worktree_reconcile_tombstone_skipped",
                std::time::Duration::ZERO,
            );
            continue;
        }
        let git_marker = match std::fs::metadata(path.join(".git")) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => {
                complete = false;
                false
            }
        };
        observed.push(crate::worktree_reconcile::ObservedDirectory {
            path: path.to_string_lossy().into_owned(),
            git_marker,
            estimated_bytes: None,
        });
    }
    if complete {
        WorktreeDirectoryScan::Complete
    } else {
        WorktreeDirectoryScan::Incomplete
    }
}

pub(super) fn scan_worktree_roots<I, F>(
    roots: &[PathBuf],
    observed: &mut Vec<crate::worktree_reconcile::ObservedDirectory>,
    deadline: Option<std::time::Instant>,
    mut read_root: F,
) -> bool
where
    I: IntoIterator<Item = std::io::Result<std::fs::DirEntry>>,
    F: FnMut(&Path) -> std::io::Result<I>,
{
    let mut complete = true;
    for root in roots {
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return false;
        }
        let entries = match read_root(root) {
            Ok(entries) => entries,
            Err(_) => {
                // An unreadable root is not drift; claiming it held nothing
                // would understate the problem this sweep exists to surface.
                complete = false;
                continue;
            }
        };
        match collect_worktree_directory_entries(entries, observed, deadline) {
            WorktreeDirectoryScan::Complete => {}
            WorktreeDirectoryScan::Incomplete => complete = false,
            WorktreeDirectoryScan::DeadlineReached => return false,
        }
    }
    complete
}

pub(super) fn size_unclaimed_directories<F>(
    entries: &mut [crate::worktree_reconcile::ReconciledDirectory],
    mut size_directory: F,
) -> bool
where
    F: FnMut(&Path) -> std::io::Result<u64>,
{
    let mut complete = true;
    for entry in entries.iter_mut().filter(|entry| entry.unclaimed()) {
        match size_directory(Path::new(&entry.path)) {
            Ok(bytes) => entry.estimated_bytes = Some(bytes),
            Err(_) => {
                entry.estimated_bytes = None;
                complete = false;
            }
        }
    }
    complete
}
