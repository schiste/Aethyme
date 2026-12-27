//! Which directories are build artefacts, and whether a path is inside another.

use super::*;

/// Whether a directory name is regenerable build output in the shared
/// catalog (see [`crate::artifact_catalog`]).
pub fn is_artefact_directory(name: &str) -> bool {
    crate::artifact_catalog::is_catalogued(name, &[])
}

/// Whether a directory name is regenerable build output under the built-in
/// catalog plus additive configured names. Configuration never removes a
/// built-in name from the catalog.
pub fn is_artefact_directory_with_extras(name: &str, extras: &[String]) -> bool {
    crate::artifact_catalog::is_catalogued(name, extras)
}

/// Decide whether a candidate found under `worktree` may be reclaimed.
///
/// `active` names worktrees whose sessions are *working*, not merely open.
/// Their artefacts are reported so the space is accounted for, but never
/// removed: deleting a `target/` under a running build turns a disk problem
/// into a corrupt one.
///
/// The distinction is the whole point. Protecting every open session would
/// protect exactly the worktrees this exists to reclaim -- a session that
/// cannot be closed (#152) stays open indefinitely while doing nothing, and
/// its build output is the largest reclaimable thing on the disk. An idle or
/// stale session is named in the plan an operator reviews, so nothing is
/// deleted without someone seeing whose it was.
pub fn classify(path: &Path, worktree: &Path, bytes: u64, active: &[PathBuf]) -> ReclaimCandidate {
    // A session row and a scan can spell one directory differently: `start
    // --adopt` records the canonical `/private/var/...` where the scan walks
    // `/var/...` on macOS. Exact comparison alone let an adopted, working
    // session's build output be proposed for deletion.
    let is_active = active.iter().any(|candidate| candidate == worktree)
        || std::fs::canonicalize(worktree).is_ok_and(|worktree| {
            active
                .iter()
                .any(|candidate| std::fs::canonicalize(candidate).is_ok_and(|c| c == worktree))
        });
    ReclaimCandidate {
        path: path.to_path_buf(),
        worktree: worktree.to_path_buf(),
        bytes: Some(bytes),
        reclaimable: !is_active,
        reason: if is_active {
            "session is still active; a build may be running against it".into()
        } else {
            "regenerable build output for an inactive session".into()
        },
    }
}

/// Refuse to delete anything that is not inside `root`.
///
/// The plan is reviewed as text and applied later, so the path it names must be
/// re-proved to be somewhere this command is allowed to delete from. A `..`
/// component or an absolute path pointing elsewhere must not survive review.
pub fn is_within(root: &Path, path: &Path) -> bool {
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return false;
    }
    path.starts_with(root) && path != root
}
