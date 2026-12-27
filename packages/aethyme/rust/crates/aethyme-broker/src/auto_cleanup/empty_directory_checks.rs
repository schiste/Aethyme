//! Whether an ignored directory holds no file, within a bound.

use super::*;

/// Entries (directories and their entries) all of one re-check's
/// [`ignored_directory_holds_no_files`] walks read together before they stop
/// and call the directory being walked not empty.
pub(super) const EMPTY_IGNORED_DIRECTORY_ENTRY_LIMIT: usize = 4_096;

/// Directory levels one walk descends before it calls the directory not
/// empty.
pub(super) const EMPTY_IGNORED_DIRECTORY_DEPTH_LIMIT: usize = 128;

/// What the empty-directory walks of one re-check may still spend: entries
/// shared across every ignored root, and a deadline.
#[derive(Debug)]
pub(crate) struct EmptyDirectoryWalkBudget {
    pub(super) entries_left: usize,
    pub(super) deadline: Instant,
}

impl EmptyDirectoryWalkBudget {
    pub(crate) fn new(entries: usize, deadline: Instant) -> Self {
        Self {
            entries_left: entries,
            deadline,
        }
    }

    /// Spend one entry; `false` once the entries or the time are gone.
    fn spend(&mut self) -> bool {
        if self.entries_left == 0 || Instant::now() >= self.deadline {
            return false;
        }
        self.entries_left -= 1;
        true
    }
}

/// Whether the ignored path `relative` of `worktree` is a real directory
/// (never a link) whose whole subtree holds only directories: no regular
/// file, link or special node. Never follows a link, and spends `budget`
/// for every directory it opens and every entry it reads; any entry it
/// cannot read, a subtree deeper than its depth limit, and a budget that
/// runs out answer `false` (the directory keeps the checkout). An empty
/// directory holds no work: the recovery archive of such a directory is
/// zero files.
pub(crate) fn ignored_directory_holds_no_files(
    worktree: &Path,
    relative: &str,
    budget: &mut EmptyDirectoryWalkBudget,
) -> bool {
    let root = worktree.join(relative.trim_end_matches('/'));
    match std::fs::symlink_metadata(&root) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        _ => return false,
    }
    let mut pending = vec![(root, 0_usize)];
    while let Some((directory, depth)) = pending.pop() {
        if depth > EMPTY_IGNORED_DIRECTORY_DEPTH_LIMIT || !budget.spend() {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(&directory) else {
            return false;
        };
        for entry in entries {
            if !budget.spend() {
                return false;
            }
            let Ok(entry) = entry else {
                return false;
            };
            // `DirEntry::file_type` does not follow a link.
            let Ok(file_type) = entry.file_type() else {
                return false;
            };
            if !file_type.is_dir() || file_type.is_symlink() {
                return false;
            }
            pending.push((entry.path(), depth + 1));
        }
    }
    true
}
