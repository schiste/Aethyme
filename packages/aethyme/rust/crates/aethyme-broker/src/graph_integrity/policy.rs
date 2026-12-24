//! The graph policy and graph of a commit.

use super::*;

pub(crate) fn load_graph_policy_at_commit(
    repository: &crate::GitRepo,
    commit: &str,
) -> Result<GraphIntegrityPolicy, crate::BrokerOpError> {
    if let Some(reason) = crate::git::graph_verification_environment_refusal() {
        return Err(crate::BrokerError::Io {
            path: repository.root().to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, reason),
        }
        .into());
    }
    let _git_environment = crate::git::graph_verification_git_guard();
    match repository.config_toml_at_commit(commit, "config")? {
        Some(text) => Ok(GraphIntegrityPolicy::parse(&text)?),
        None => Ok(GraphIntegrityPolicy::default()),
    }
}

/// Whether `commit` has committed graph fragments, under the graph
/// verification Git guard. An environment that refuses graph verification
/// is an error, as for every other graph read.
pub(crate) fn commit_has_committed_graph(
    repository: &crate::GitRepo,
    commit: &str,
) -> Result<bool, String> {
    if let Some(reason) = crate::git::graph_verification_environment_refusal() {
        return Err(reason.into());
    }
    let _git_environment = crate::git::graph_verification_git_guard();
    let _span = crate::phase_telemetry::span("graph_integrity_absent_check");
    repository
        .tree_has_path(commit, GRAPH_DIRECTORY)
        .map_err(|error| error.to_string())
}

pub(super) fn graph_error(
    tree_hash: String,
    policy_digest: String,
    engine_version: Option<String>,
    reason: String,
) -> GraphIntegrityOutcome {
    GraphIntegrityOutcome {
        status: GraphIntegrityStatus::Error,
        enforced: true,
        tree_hash,
        policy_digest,
        engine_version,
        changed_paths: Vec::new(),
        reason,
    }
}
