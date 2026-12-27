//! What Git state protects from reclaim.

use super::*;

/// Why Git forbids reclaiming `path`, if it does.
///
/// A matching name is not evidence of build output: projects commit `dist/`
/// and `build/`, and deleting those destroyed tracked files. Only a
/// directory Git ignores and holds no tracked file under is disposable.
pub(super) fn git_protection(
    checkout: Option<&crate::git::GitRepo>,
    worktree: &Path,
    path: &Path,
) -> Option<String> {
    let Some(checkout) = checkout else {
        return Some("not a Git checkout, so nothing shows this directory is disposable".into());
    };
    let Some(relative) = path
        .strip_prefix(worktree)
        .ok()
        .and_then(|relative| relative.to_str())
    else {
        return Some("path cannot be expressed relative to its worktree".into());
    };
    // Tracked files first: `check-ignore` also reports a directory holding
    // them as not ignored, and "tracked" is the reason that matters.
    match checkout.is_tracked(relative) {
        Ok(false) => {}
        Ok(true) => return Some("Git tracks files under this directory".into()),
        Err(error) => return Some(format!("cannot check for tracked files: {error}")),
    }
    (!checkout.path_is_ignored(relative))
        .then(|| "Git does not ignore this directory, so it is not known to be build output".into())
}

/// Keep candidates in worktrees no session of this repository records.
///
/// "Not active" must not include "unknown": a worktree whose session row was
/// lost, or that was made outside the broker, has no owner who reviewed it.
pub fn protect_unrecorded_worktrees(candidates: &mut [ReclaimCandidate], recorded: &[PathBuf]) {
    // Session rows and a scan can spell one directory differently, e.g.
    // macOS `/var/...` versus `/private/var/...`.
    let canonical: Vec<PathBuf> = recorded
        .iter()
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .collect();
    for candidate in candidates.iter_mut().filter(|c| c.reclaimable) {
        let known = recorded.contains(&candidate.worktree)
            || std::fs::canonicalize(&candidate.worktree)
                .is_ok_and(|worktree| canonical.contains(&worktree));
        if !known {
            candidate.reclaimable = false;
            candidate.reason = UNRECORDED_WORKTREE_REASON.into();
        }
    }
}
