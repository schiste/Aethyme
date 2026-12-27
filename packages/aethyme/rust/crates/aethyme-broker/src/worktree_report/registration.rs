//! Matching a checkout to its Git registration.

use super::*;

pub(super) fn git_state(entry: &GitWorktreeInfo) -> GitWorktreeState {
    GitWorktreeState {
        head: entry.head.clone(),
        detached: entry.detached,
        locked: entry.locked,
        lock_reason: entry.lock_reason.clone(),
        prunable: entry.prunable,
        prunable_reason: entry.prunable_reason.clone(),
    }
}

pub(super) fn short_branch(branch: Option<&str>) -> Option<String> {
    branch.map(|branch| {
        branch
            .strip_prefix("refs/heads/")
            .unwrap_or(branch)
            .to_string()
    })
}

pub(super) fn identify_registration(
    root: &Path,
    inventory: Result<&[GitWorktreeInfo], &str>,
) -> (Option<GitWorktreeState>, Option<bool>, Option<String>) {
    let entries = match inventory {
        Ok(entries) => entries,
        Err(error) => return (None, None, Some(error.to_string())),
    };
    match entries.iter().find(|entry| same_path(&entry.path, root)) {
        Some(entry) => (Some(git_state(entry)), Some(true), None),
        None => (None, Some(false), None),
    }
}
