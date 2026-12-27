//! Keeping worktrees with recent work.

use super::*;

/// Keep candidates in worktrees whose Git index changed within `window_ms`.
///
/// An index whose timestamp cannot be read counts as recent: not knowing when
/// someone last worked here is not evidence that nobody did.
pub fn protect_recently_worked_worktrees(
    candidates: &mut [ReclaimCandidate],
    now_ms: i64,
    window_ms: i64,
) {
    for candidate in candidates.iter_mut().filter(|c| c.reclaimable) {
        let Some(index) = git_index_path(&candidate.worktree) else {
            continue;
        };
        if !index.exists() {
            continue;
        }
        let age_ms = std::fs::metadata(&index)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|since| now_ms.saturating_sub(since.as_millis() as i64));
        match age_ms {
            Some(age_ms) if age_ms >= window_ms => {}
            Some(age_ms) => {
                candidate.reclaimable = false;
                candidate.reason = format!(
                    "Git index changed {} min ago; someone worked here within the last {} h",
                    age_ms / 60_000,
                    window_ms / 3_600_000
                );
            }
            None => {
                candidate.reclaimable = false;
                candidate.reason = "cannot read when this worktree's Git index last changed".into();
            }
        }
    }
}

/// The index file of the checkout rooted at `worktree`: `.git/index` for a
/// primary checkout, `<gitdir>/index` for a linked worktree whose `.git` is a
/// `gitdir:` pointer file.
pub(super) fn git_index_path(worktree: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    let metadata = std::fs::symlink_metadata(&dot_git).ok()?;
    if metadata.is_dir() {
        return Some(dot_git.join("index"));
    }
    let pointer = std::fs::read_to_string(&dot_git).ok()?;
    let gitdir = pointer
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))?
        .trim();
    Some(worktree.join(gitdir).join("index"))
}
