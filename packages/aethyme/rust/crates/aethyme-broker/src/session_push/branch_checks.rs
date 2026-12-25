//! Whether a branch may be pushed as a session branch.

use super::*;

/// Why `branch` may not be published by `broker push`, if it may not.
pub(crate) fn branch_refusal(branch: &str, default_branch: &str) -> Option<String> {
    let Some(name) = branch.strip_prefix(SESSION_BRANCH_PREFIX) else {
        return Some(format!(
            "{branch:?} is not a session branch; broker push publishes only \
             {SESSION_BRANCH_PREFIX}* branches"
        ));
    };
    if name.is_empty() {
        return Some(format!("{branch:?} is not a session branch"));
    }
    if branch == default_branch || branch.starts_with("refs/") || branch.contains("..") {
        return Some(format!("{branch:?} is not a publishable session branch"));
    }
    None
}

/// Whether the trusted repository policy authorizes session-branch pushes.
///
/// Read from the committed `.aethyme/config.toml` at the default branch's
/// remote-tracking ref -- never from a worktree or the session's own branch,
/// which the pushing agent could have edited. This is the same rule `ship`
/// applies to its delivery policy (a copy of the default branch), taken from
/// the last fetch rather than a network read.
/// [`push_authorized`] for readers that only report or tighten: `status`,
/// `doctor`, `finish`. No tracked default branch, or a policy that cannot be
/// read, means "not opted in" rather than an error, so those commands keep
/// working in a repository `broker push` would refuse.
pub(crate) fn session_push_enabled(repo: &GitRepo) -> bool {
    tracked_default(repo).is_some_and(|default| push_authorized(repo, &default).unwrap_or(false))
}
