//! Whether the primary checkout's default branch can be fast-forwarded.

use super::*;

pub(crate) fn assess_local_main_sync_repo(
    repo: &GitRepo,
    default_branch: &str,
    default_branch_ref: &str,
    expected_head: &str,
    confirm: &str,
) -> Result<LocalMainSyncAssessment, String> {
    let current_branch = repo.current_branch().map_err(|error| error.to_string())?;
    let current_head = repo.head_commit().map_err(|error| error.to_string())?;
    let current_ref = repo
        .resolve_ref(default_branch_ref)
        .ok_or_else(|| format!("{default_branch_ref} no longer resolves"))?;
    let mut tracked_dirty_paths = repo
        .tracked_dirty_paths()
        .map_err(|error| error.to_string())?;
    let mut untracked_paths = repo.untracked_paths().map_err(|error| error.to_string())?;
    tracked_dirty_paths.sort();
    tracked_dirty_paths.dedup();
    untracked_paths.sort();
    untracked_paths.dedup();
    let fast_forward = repo.is_ancestor(&current_head, confirm);
    let incoming_paths = if fast_forward {
        repo.changed_between(&current_head, confirm)
            .map_err(|error| error.to_string())?
    } else {
        Vec::new()
    };
    let mut conflicting_untracked_paths = untracked_paths
        .iter()
        .filter(|untracked| {
            incoming_paths
                .iter()
                .any(|incoming| checkout_paths_collide(untracked, incoming))
        })
        .cloned()
        .collect::<Vec<_>>();
    conflicting_untracked_paths.sort();
    conflicting_untracked_paths.dedup();
    let current_branch_matches = current_branch == default_branch;
    let local_head_unchanged = current_head == expected_head && current_ref == expected_head;
    let safe = current_branch_matches
        && local_head_unchanged
        && fast_forward
        && tracked_dirty_paths.is_empty()
        && conflicting_untracked_paths.is_empty();
    Ok(LocalMainSyncAssessment {
        safe,
        tracked_dirty_paths,
        untracked_paths,
    })
}

pub(super) fn checkout_paths_collide(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b)
            .is_some_and(|suffix| suffix.starts_with('/'))
        || b.strip_prefix(a)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

pub(crate) fn ls_remote_sha(output: &str, ref_name: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let (sha, name) = line.split_once('\t')?;
        (name == ref_name
            && sha.len() == 40
            && sha.chars().all(|character| character.is_ascii_hexdigit()))
        .then(|| sha.to_string())
    })
}
