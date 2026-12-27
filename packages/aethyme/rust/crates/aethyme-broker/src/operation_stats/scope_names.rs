//! The scope an operation is known to have.

/// The branch a session-branch commit or push names, without its audit prefix,
/// so a commit and a push of the same branch compare equal.
pub(super) fn session_branch_scope(scope: &str) -> Option<&str> {
    ["session-push:", "session-commit:", "git-ref/"]
        .iter()
        .find_map(|prefix| scope.strip_prefix(prefix))
        .filter(|rest| rest.starts_with("refs/heads/"))
}

pub(super) fn known_scope(scope: &str) -> Option<&str> {
    if scope == "repository" || scope.is_empty() {
        return None;
    }
    if let Some(branch) = session_branch_scope(scope) {
        return Some(branch);
    }
    (scope.starts_with("ref:")
        || scope.starts_with("refs/")
        || scope.starts_with("pull/")
        || scope.starts_with("issue/"))
    .then_some(scope)
}
