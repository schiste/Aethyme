//! The state of a session, and classifying a pair.

use super::*;

pub(super) fn session_state(checkout: &GitRepo, paths: &[String]) -> Result<SessionState, String> {
    let head = checkout.head_commit().map_err(|error| error.to_string())?;
    let commit = checkout
        .working_state_commit(paths)
        .map_err(|error| error.to_string())?
        .unwrap_or(head);
    let identity = checkout
        .commit_tree_id(&commit)
        .map_err(|error| error.to_string())?;
    let untracked = checkout
        .untracked_candidates_readonly(paths)
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|path| paths.contains(path))
        .collect();
    Ok(SessionState {
        commit,
        identity,
        untracked,
        root: checkout.root().to_path_buf(),
    })
}

pub(super) fn input_key(left: &SessionState, right: &SessionState, paths: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(left.identity.as_bytes());
    hasher.update(b"\0");
    hasher.update(right.identity.as_bytes());
    for path in paths {
        hasher.update(b"\n");
        hasher.update(path.as_bytes());
        // Untracked content is not in either tree, so it must key the cache.
        for state in [left, right] {
            if state.untracked.contains(path) {
                hasher.update(b"\0untracked\0");
                hasher.update(std::fs::read(state.root.join(path)).unwrap_or_default());
            }
        }
    }
    format!("{:x}", hasher.finalize())
}

/// Classify one pair with Git's merge condition.
pub(super) fn classify(
    main: &GitRepo,
    left: &SessionState,
    right: &SessionState,
    paths: &[String],
) -> Result<Vec<String>, String> {
    let simulation = main
        .merge_tree_simulate(&left.commit, &right.commit)
        .map_err(|error| error.to_string())?;
    let mut conflicting: BTreeSet<String> = simulation
        .conflicts
        .into_iter()
        .filter(|path| paths.contains(path))
        .collect();
    // An untracked file is invisible to the merge. Two sessions creating the
    // same file conflict exactly when their contents differ.
    for path in paths {
        if left.untracked.contains(path) || right.untracked.contains(path) {
            let read = |state: &SessionState| std::fs::read(state.root.join(path)).ok();
            if read(left) != read(right) {
                conflicting.insert(path.clone());
            }
        }
    }
    Ok(conflicting.into_iter().collect())
}
