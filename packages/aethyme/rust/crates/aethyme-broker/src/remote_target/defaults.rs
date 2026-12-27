//! The default remote and checking remote names.

use super::*;

pub(super) fn default_command_remote(
    repo: &GitRepo,
    command: &str,
) -> Result<(String, RemoteCommandSelectionEvidence), RemoteTargetError> {
    let command = command_name(command)?;
    if command == "ls-remote" {
        return Err(RemoteTargetError::MissingCommandRemote { command });
    }
    let branch = repo.current_branch().ok();
    if command == "push" {
        if let Some(remote) = branch
            .as_deref()
            .and_then(|branch| repo.config_get(&format!("branch.{branch}.pushRemote")))
        {
            return local_remote_or(
                command,
                remote,
                RemoteCommandSelectionEvidence::BranchPushRemote,
            );
        }
        if let Some(remote) = repo.config_get("remote.pushDefault") {
            return local_remote_or(
                command,
                remote,
                RemoteCommandSelectionEvidence::RemotePushDefault,
            );
        }
    }
    if let Some(remote) = branch
        .as_deref()
        .and_then(|branch| repo.config_get(&format!("branch.{branch}.remote")))
    {
        return local_remote_or(
            command,
            remote,
            RemoteCommandSelectionEvidence::BranchRemote,
        );
    }
    if repo.remotes()?.iter().any(|remote| remote == "origin") {
        return Ok((
            "origin".into(),
            RemoteCommandSelectionEvidence::OriginFallback,
        ));
    }
    Err(RemoteTargetError::MissingCommandRemote { command })
}

fn local_remote_or(
    command: &'static str,
    remote: String,
    selection: RemoteCommandSelectionEvidence,
) -> Result<(String, RemoteCommandSelectionEvidence), RemoteTargetError> {
    if remote == "." {
        Err(RemoteTargetError::MissingCommandRemote { command })
    } else {
        Ok((remote, selection))
    }
}

pub(super) fn validate_remote_name(remote_name: &str) -> Result<(), RemoteTargetError> {
    if remote_name.trim().is_empty()
        || remote_name != remote_name.trim()
        || remote_name.starts_with('-')
        || remote_name.chars().any(char::is_whitespace)
    {
        return Err(RemoteTargetError::InvalidRemoteName);
    }
    Ok(())
}

pub(super) fn normalize_assertion(assertion: &str) -> Result<String, RemoteTargetError> {
    let assertion = assertion.trim();
    if assertion.is_empty()
        || assertion.contains("://")
        || assertion.contains('@')
        || assertion.contains(':')
        || assertion.contains('?')
        || assertion.contains('#')
    {
        return Err(RemoteTargetError::InvalidAssertion {
            reason: "expected a repository path such as owner/repo",
        });
    }
    normalize_repository_path(assertion)
        .map_err(|reason| RemoteTargetError::InvalidAssertion { reason })
}
