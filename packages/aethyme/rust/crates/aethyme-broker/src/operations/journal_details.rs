//! Session mismatch and journal details.

use super::*;

/// Refuse a `--repo` that none of the session worktree's remotes identify.
///
/// A session id is resolved against the broker of the caller's directory, so
/// `--session 4 --repo owner/other` run from the wrong checkout picks up this
/// repository's session 4 and would run, journaled under it, against an
/// unrelated repository. Any configured remote counts, so a fork whose
/// `upstream` names the target still passes. A worktree whose remotes cannot
/// be resolved at all gives no evidence either way and is left alone.
pub(crate) fn refuse_session_repository_mismatch(
    session_id: i64,
    worktree: &Path,
    requested: &str,
) -> Result<(), BrokerOpError> {
    let Ok(repo) = crate::GitRepo::discover(worktree) else {
        return Ok(());
    };
    let Ok(remotes) = repo.remotes() else {
        return Ok(());
    };
    let mut mismatched = Vec::new();
    for remote in &remotes {
        match repo.resolve_remote_target(remote, Some(requested)) {
            Ok(_) => return Ok(()),
            Err(crate::RemoteTargetError::AssertionMismatch { resolved, .. }) => {
                mismatched.push(format!("{remote}: {resolved}"));
            }
            Err(_) => {}
        }
    }
    if mismatched.is_empty() {
        return Ok(());
    }
    Err(BrokerOpError::SessionRepositoryMismatch {
        session_id,
        requested: requested.trim().to_string(),
        session_repositories: mismatched.join(", "),
        worktree: worktree.display().to_string(),
    })
}

pub(super) fn journal_details(
    classification: &'static str,
    resolved_target: Option<&crate::ResolvedRemoteTarget>,
    github_target: Option<&crate::ResolvedGithubTarget>,
    extra: serde_json::Value,
) -> serde_json::Value {
    let mut details = json!({ "classification": classification });
    if let Some(target) = resolved_target {
        details["resolved_target"] = json!(target);
    }
    if let Some(target) = github_target {
        details["github_target"] = json!(target);
    }
    if let (Some(details), Some(extra)) = (details.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            details.insert(key.clone(), value.clone());
        }
    }
    details
}
