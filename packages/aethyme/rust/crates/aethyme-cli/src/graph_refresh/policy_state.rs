//! Graph policy and engine compatibility at a commit.

use super::*;

pub(super) fn graph_policy_at_commit(
    repository: &GitRepo,
    commit: &str,
) -> Result<(GraphIntegrityPolicy, u64), String> {
    match repository
        .config_toml_at_commit(commit, "config")
        .map_err(|error| error.to_string())?
    {
        Some(text) => {
            let bytes = text.len() as u64;
            GraphIntegrityPolicy::parse(&text)
                .map(|policy| (policy, bytes))
                .map_err(|error| error.to_string())
        }
        None => Ok((GraphIntegrityPolicy::default(), 0)),
    }
}

pub(super) fn engine_version_at_commit(
    repository: &GitRepo,
    commit: &str,
) -> Result<(Option<String>, u64), String> {
    let value = repository
        .file_at_commit(commit, ".aethyme/engine-version")
        .map_err(|error| error.to_string())?;
    let bytes = value.as_ref().map_or(0, |version| version.len() as u64);
    Ok((
        value
            .map(|version| version.trim().to_string())
            .filter(|version| !version.is_empty()),
        bytes,
    ))
}

pub(super) fn graph_compatibility(
    policy: &GraphIntegrityPolicy,
    pinned_engine_version: Option<&str>,
) -> GraphRefreshCompatibility {
    if !policy.enforces_committed_fragments() {
        GraphRefreshCompatibility::AuthorityDisabled
    } else if pinned_engine_version.is_none() {
        GraphRefreshCompatibility::MissingEnginePin
    } else if pinned_engine_version != Some(env!("CARGO_PKG_VERSION")) {
        GraphRefreshCompatibility::VersionMismatch
    } else {
        GraphRefreshCompatibility::Compatible
    }
}

pub(super) fn compatibility_blockers(
    compatibility: GraphRefreshCompatibility,
    pinned_engine_version: Option<&str>,
) -> Vec<String> {
    match compatibility {
        GraphRefreshCompatibility::AuthorityDisabled => Vec::new(),
        GraphRefreshCompatibility::MissingEnginePin => vec![
            "committed .aethyme/engine-version is missing or unreadable; never invent or rewrite the pin during refresh"
                .into(),
        ],
        GraphRefreshCompatibility::VersionMismatch => vec![format!(
            "repository graph pin {} does not match installed Aethyme {}; install the signed compatible release or migrate the repository policy explicitly",
            pinned_engine_version.unwrap_or("<missing>"),
            env!("CARGO_PKG_VERSION")
        )],
        GraphRefreshCompatibility::Compatible => Vec::new(),
    }
}
