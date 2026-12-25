//! The state of the paths a remembered verdict names.

use super::*;

/// The first changed path a `uncommitted_changes` or
/// `unmarked_tracked_deletions` reason names (`..., first: <path>`).
pub(super) fn changed_path_of(reason: &str) -> Option<&str> {
    reason
        .split_once(", first: ")
        .map(|(_, path)| path.trim_end_matches('/'))
        .filter(|path| !path.is_empty())
}

/// The paths around the first changed path a keep named: the path itself,
/// its directory, and that directory's `.gitignore`. For the checkout to
/// become clean that path must be committed (HEAD and the index move),
/// staged (the index moves), reverted or deleted (it or its directory
/// moves), or ignored (an exclude file moves).
pub(super) fn changed_path_files(worktree: &Path, first: &str) -> [PathBuf; 3] {
    let parent = first.rsplit_once('/').map_or("", |(parent, _)| parent);
    let directory = if parent.is_empty() {
        worktree.to_path_buf()
    } else {
        worktree.join(parent)
    };
    let gitignore = directory.join(".gitignore");
    [worktree.join(first), directory, gitignore]
}

pub(super) fn changed_path_parts(worktree: &Path, first: &str) -> Vec<String> {
    let [path, directory, gitignore] = changed_path_files(worktree, first);
    vec![
        format!("path={}", file_state(&path)),
        format!("directory={}", file_state(&directory)),
        format!("directory/.gitignore={}", file_state(&gitignore)),
    ]
}

/// Whether `path` was modified at or after `since_ms` less the settle time.
pub(super) fn modified_since(path: &Path, since_ms: i64) -> bool {
    std::fs::symlink_metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|modified| {
            i64::try_from(modified.as_millis()).unwrap_or(i64::MAX)
                >= since_ms.saturating_sub(memo_settle_ms())
        })
}
