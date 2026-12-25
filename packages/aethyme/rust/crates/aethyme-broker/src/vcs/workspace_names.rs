//! The jj workspace name of a session.

use super::*;

/// The JJ workspace name of a checkout directory or branch slug. Equal to
/// the slug, except for the one name JJ already gives the main checkout: a
/// session named `default` could not start, and forgetting its workspace
/// would have named the main one. Slugs never contain a dot.
pub(crate) fn workspace_name_for(slug: &str) -> &str {
    if slug == JJ_MAIN_WORKSPACE {
        "default.session"
    } else {
        slug
    }
}

pub(super) fn session_workspace_name(branch: &str) -> Result<&str, String> {
    branch
        .strip_prefix("agent/")
        .filter(|name| !name.is_empty())
        .map(workspace_name_for)
        .ok_or_else(|| format!("spawned JJ workspace has no agent/<slug> branch: {branch}"))
}

pub(crate) fn workspace_name(worktree: &Path) -> Option<String> {
    worktree
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| workspace_name_for(name).to_owned())
}
