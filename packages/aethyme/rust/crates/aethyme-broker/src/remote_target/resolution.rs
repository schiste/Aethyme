//! Resolving a configured remote.

use super::*;

pub fn resolve_remote_target(
    repo: &GitRepo,
    remote_name: &str,
    caller_assertion: Option<&str>,
) -> Result<ResolvedRemoteTarget, RemoteTargetError> {
    resolve_remote_target_with_selection(
        repo,
        remote_name,
        caller_assertion,
        RemoteCommandSelectionEvidence::ExplicitArgument,
    )
}

/// Resolve the actual configured remote selected by one remote Git command.
///
/// This deliberately supports only single-target command forms. Direct URLs,
/// multi-remote fetches, and commands whose grammar cannot be classified are
/// refused rather than journaled under the caller's assertion.
pub fn resolve_remote_command_target(
    repo: &GitRepo,
    args: &[String],
    caller_assertion: Option<&str>,
) -> Result<ResolvedRemoteTarget, RemoteTargetError> {
    let command = args.first().map(String::as_str).unwrap_or_default();
    let (explicit, explicit_source) = command_remote_argument(command, &args[1..])?;
    let (remote_name, selection) = match explicit {
        Some(remote) => (remote, explicit_source),
        None => default_command_remote(repo, command)?,
    };
    if !repo.remotes()?.iter().any(|remote| remote == &remote_name) {
        return Err(RemoteTargetError::UnknownCommandRemote {
            command: command_name(command)?,
        });
    }
    resolve_remote_target_with_selection(repo, &remote_name, caller_assertion, selection)
}

fn resolve_remote_target_with_selection(
    repo: &GitRepo,
    remote_name: &str,
    caller_assertion: Option<&str>,
    command_selection: RemoteCommandSelectionEvidence,
) -> Result<ResolvedRemoteTarget, RemoteTargetError> {
    validate_remote_name(remote_name)?;
    let fetch = parse_remote_url(&repo.remote_url(remote_name)?, repo.root(), "fetch")?;
    let push_urls = repo.remote_push_urls(remote_name)?;
    if push_urls.len() != 1 {
        return Err(RemoteTargetError::AmbiguousPushUrls {
            remote: remote_name.into(),
            count: push_urls.len(),
        });
    }
    let push = parse_remote_url(&push_urls[0], repo.root(), "push")?;
    if fetch.coordination_key != push.coordination_key {
        return Err(RemoteTargetError::FetchPushMismatch {
            fetch_key: fetch.coordination_key,
            push_key: push.coordination_key,
        });
    }

    let caller_assertion = caller_assertion.map(str::trim).map(str::to_string);
    let normalized_assertion = caller_assertion
        .as_deref()
        .map(normalize_assertion)
        .transpose()?;
    let assertion_evidence = match normalized_assertion.as_deref() {
        Some(assertion)
            if canonical_repository_path(&fetch.normalized_host, assertion)
                == canonical_repository_path(&fetch.normalized_host, &fetch.repository_path) =>
        {
            RemoteAssertionEvidence::MatchedRepositoryPath
        }
        Some(assertion) => {
            return Err(RemoteTargetError::AssertionMismatch {
                assertion: assertion.into(),
                resolved: fetch.repository_path,
            });
        }
        None => RemoteAssertionEvidence::NotSupplied,
    };

    Ok(ResolvedRemoteTarget {
        normalized_host: fetch.normalized_host,
        repository_path: fetch.repository_path.clone(),
        coordination_key: fetch.coordination_key,
        display_slug: fetch.repository_path,
        remote_name: remote_name.into(),
        fetch_url: fetch.sanitized_url,
        push_url: push.sanitized_url,
        caller_assertion,
        evidence: RemoteResolutionEvidence {
            command_selection,
            fetch: RemoteUrlEvidence {
                source: RemoteUrlSource::GitRemoteGetUrl,
                syntax: fetch.syntax,
            },
            push: RemoteUrlEvidence {
                source: RemoteUrlSource::GitRemoteGetPushUrl,
                syntax: push.syntax,
            },
            identity: RemoteIdentityEvidence::FetchAndPushMatched,
            caller_assertion: assertion_evidence,
        },
    })
}
