//! Checking which repository a command names.

use super::*;

pub(super) fn validate_repository(value: &str) -> Result<(), GithubTargetError> {
    let mut parts = value.split('/');
    let owner = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default();
    let valid_component = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    };
    if !valid_component(owner) || !valid_component(name) || parts.next().is_some() {
        return Err(GithubTargetError::InvalidRepository {
            value: value.into(),
        });
    }
    Ok(())
}

pub(super) fn reject_alternate_repository_flags(args: &[String]) -> Result<(), GithubTargetError> {
    if args.iter().any(|arg| {
        matches!(arg.as_str(), "-R" | "--repo" | "--hostname")
            || arg.starts_with("--repo=")
            || arg.starts_with("--hostname=")
            || arg.starts_with("-R=")
            || arg
                .strip_prefix("-R")
                .is_some_and(|value| !value.is_empty())
    }) {
        return Err(GithubTargetError::AlternateRepositoryFlag);
    }
    Ok(())
}

pub(super) fn api_repository_components(
    endpoint: &str,
) -> Result<Option<(&str, &str)>, GithubTargetError> {
    let path = endpoint
        .split_once("//")
        .map(|(_, authority_and_path)| {
            authority_and_path
                .split_once('/')
                .map(|(_, path)| path)
                .unwrap_or_default()
        })
        .unwrap_or(endpoint)
        .trim_start_matches('/');
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let segments: Vec<&str> = path.split('/').collect();
    let Some(repos_index) = segments
        .iter()
        .position(|segment| segment.eq_ignore_ascii_case("repos"))
    else {
        return Ok(None);
    };
    let Some(owner) = segments.get(repos_index + 1).copied() else {
        return Err(GithubTargetError::IncompleteApiRepositoryEndpoint);
    };
    let Some(repo) = segments.get(repos_index + 2).copied() else {
        return Err(GithubTargetError::IncompleteApiRepositoryEndpoint);
    };
    if owner.is_empty() || repo.is_empty() {
        return Err(GithubTargetError::IncompleteApiRepositoryEndpoint);
    }
    Ok(Some((owner, repo)))
}
