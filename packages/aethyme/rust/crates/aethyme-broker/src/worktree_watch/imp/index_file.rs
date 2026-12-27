//! The identity of a worktree's index file.

use super::*;

/// The index file of the checkout at `worktree`: `.git/index`, or the
/// index of the linked worktree its `.git` file names.
fn index_path(worktree: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    let metadata = fs::symlink_metadata(&dot_git).ok()?;
    if metadata.is_dir() {
        return Some(dot_git.join("index"));
    }
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    let text = fs::read_to_string(&dot_git).ok()?;
    let named = text.strip_prefix("gitdir:")?.trim();
    let git_dir = Path::new(named);
    let git_dir = if git_dir.is_absolute() {
        git_dir.to_path_buf()
    } else {
        worktree.join(git_dir)
    };
    Some(git_dir.join("index"))
}

pub(super) fn index_stamp(worktree: &Path) -> Option<IndexStamp> {
    let metadata = fs::metadata(index_path(worktree)?).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    Some(IndexStamp {
        modified_secs: modified.as_secs(),
        modified_nanos: modified.subsec_nanos(),
        len: metadata.len(),
    })
}
