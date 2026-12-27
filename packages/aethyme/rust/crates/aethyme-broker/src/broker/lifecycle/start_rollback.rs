//! Removing what an unregistered start created.

use super::*;

/// Refuse a start destination nested inside another checkout, without
/// listing worktrees (`git worktree list` took 17 s over 857 registrations).
/// The destination is a direct child of the broker's pool root, which root
/// preparation already refused to place inside a registered worktree; walk
/// up from the destination's parent to that root, inclusive, and refuse if
/// any of them carries a `.git` file or directory.
pub(super) fn refuse_nested_pool_destination(
    pool_root: &Path,
    destination: &Path,
) -> Result<(), BrokerOpError> {
    let Some(mut current) = destination.parent() else {
        return Ok(());
    };
    loop {
        if std::fs::symlink_metadata(current.join(".git")).is_ok() {
            return Err(BrokerOpError::NestedWorktreePath {
                path: destination.to_path_buf(),
                owner: current.to_path_buf(),
            });
        }
        if current == pool_root {
            return Ok(());
        }
        match current.parent() {
            Some(parent) if parent.starts_with(pool_root) => current = parent,
            _ => return Ok(()),
        }
    }
}

pub(in super::super) fn rollback_unregistered_start(
    repo: &GitRepo,
    worktree_path: &Path,
    branch: &str,
    base: &str,
    created_log: Option<&CreatedAgentLog>,
) -> Vec<String> {
    let inventory = match repo.worktree_inventory() {
        Ok(inventory) => inventory,
        Err(error) => {
            return vec![format!(
                "could not verify the created worktree before rollback: {error}; retained worktree {} and branch {branch}",
                worktree_path.display()
            )];
        }
    };
    let Some(entry) = inventory
        .iter()
        .find(|entry| same_path(&entry.path, worktree_path))
    else {
        return vec![format!(
            "created worktree {} is no longer in Git's inventory; retained its path/branch and log for inspection",
            worktree_path.display()
        )];
    };
    let expected_branch = format!("refs/heads/{branch}");
    // `jj workspace add` leaves HEAD detached at the base until the session
    // branch is created, so a failure in between has no branch to name.
    let jj_before_branch = entry.branch.is_none() && worktree_path.join(".jj").is_dir();
    if (entry.branch.as_deref() != Some(expected_branch.as_str()) && !jj_before_branch)
        || entry.head.as_deref() != Some(base)
    {
        return vec![format!(
            "created worktree identity changed before rollback (path {}, branch {:?}, head {:?}); retained it and log for inspection",
            worktree_path.display(),
            entry.branch,
            entry.head
        )];
    }
    let worktree = match GitRepo::discover(worktree_path) {
        Ok(worktree) => worktree,
        Err(error) => {
            return vec![format!(
                "could not reopen the exact created worktree for rollback: {error}; retained {} and branch {branch}",
                worktree_path.display()
            )];
        }
    };
    match worktree.dirty_paths() {
        Ok(paths) if paths.is_empty() => {}
        Ok(paths) => {
            return vec![format!(
                "created worktree {} acquired changes before rollback ({paths:?}); retained it and log for inspection",
                worktree_path.display()
            )];
        }
        Err(error) => {
            return vec![format!(
                "could not prove created worktree {} is clean: {error}; retained it and log for inspection",
                worktree_path.display()
            )];
        }
    }
    if let Err(error) = repo.worktree_remove_without_orphan_fallback(worktree_path) {
        return vec![format!(
            "could not remove the exact clean worktree {}: {error}; retained branch {branch} and log for inspection",
            worktree_path.display()
        )];
    }
    if !path_is_explicitly_absent(worktree_path) {
        return vec![format!(
            "Git reported removal but could not prove path {} absent; retained branch {branch} and log for inspection",
            worktree_path.display()
        )];
    }
    if let Err(error) = repo.delete_branch_ref_checked(branch, base) {
        return vec![format!(
            "removed the exact clean worktree {}, but could not delete branch {branch} at expected base {base}: {error}",
            worktree_path.display()
        )];
    }
    if let Some(created_log) = created_log
        && let Err(reason) = remove_created_agent_log(created_log)
    {
        return vec![format!(
            "removed the unregistered worktree and branch but retained agent log {}: {reason}",
            created_log.path.display()
        )];
    }
    Vec::new()
}

pub(super) fn path_is_explicitly_absent(path: &Path) -> bool {
    matches!(
        std::fs::symlink_metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}
