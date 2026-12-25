//! The tracking ref and how far it is ahead of the map.

use super::*;

/// The tracking ref the map follows: `(<remote>/<branch>, commit)`.
pub(crate) fn tracking(repo: &GitRepo) -> Option<(String, String)> {
    let _span = phase_telemetry::span("main_graph_tracking");
    repo.upstream_default()
}

/// How many commits `tracked` has that the map's `commit` lacks.
pub(crate) fn commits_behind(repo: &GitRepo, commit: &str, tracked: &str) -> Option<u64> {
    if tracked == commit {
        return Some(0);
    }
    let _span = phase_telemetry::span("main_graph_related_behind");
    repo.commit_count_between(commit, tracked).ok()
}
