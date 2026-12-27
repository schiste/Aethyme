//! The default remote and checking remote names.

use super::*;

pub(super) fn default_command_remote(
    repo: &GitRepo,
    command: &str,
) -> Result<(String, RemoteCommandSelectionEvidence), RemoteTargetError> {
    let _git_scope = crate::phase_telemetry::git_caller("remote_selection");
    let command = command_name(command)?;
    if command == "ls-remote" {
        return Err(RemoteTargetError::MissingCommandRemote { command });
    }
    let branch = repo.current_branch().ok();
    let captured = branch
        .as_deref()
        .filter(|_| command == "push")
        .and_then(|name| repo.push_selection_config(name));
    let get = |i: usize, key: &str| match &captured {
        Some(values) => values[i].clone(),
        None => repo.config_get(key),
    };
    if command == "push" {
        if let Some(remote) = branch
            .as_deref()
            .and_then(|b| get(0, &format!("branch.{b}.pushRemote")))
        {
            return local_remote_or(
                command,
                remote,
                RemoteCommandSelectionEvidence::BranchPushRemote,
            );
        }
        if let Some(remote) = get(1, "remote.pushDefault") {
            return local_remote_or(
                command,
                remote,
                RemoteCommandSelectionEvidence::RemotePushDefault,
            );
        }
    }
    if let Some(remote) = branch
        .as_deref()
        .and_then(|b| get(2, &format!("branch.{b}.remote")))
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
