//! Importers, tests and docs of changed paths.

use super::*;

/// Importers, tests and docs of `paths` as of main. Paths are relative to the
/// repository root, or absolute inside the worktree `start` belongs to.
pub fn related_report(start: &Path, paths: &[String]) -> Result<RelatedReport, String> {
    let started = Instant::now();
    let unavailable = |reason: String, started: Instant| RelatedReport {
        source: "main_import_map",
        status: "unavailable",
        reason: Some(reason),
        label: None,
        graph_commit: None,
        tracking_ref: None,
        commits_behind: None,
        built_at_ms: None,
        results: Vec::new(),
        elapsed_ms: millis(started.elapsed()),
    };
    let Some(loaded) = load_main_graph(start)? else {
        return Ok(unavailable(
            "no main import map has been built yet; the PR-watch tick builds it, or run `aethyme broker advanced main-graph build`".into(),
            started,
        ));
    };
    let worktree = Some(loaded.repo.root().to_path_buf());
    let _span = phase_telemetry::span("main_graph_related_query");
    let query = loaded.map.query();
    let results = paths
        .iter()
        .map(|path| query.related(&repo_relative(path, start, worktree.as_deref())))
        .collect();
    Ok(RelatedReport {
        source: "main_import_map",
        status: "complete",
        reason: None,
        label: Some(label(&loaded)),
        graph_commit: Some(loaded.graph.meta.commit.clone()),
        tracking_ref: loaded.tracking_ref.clone(),
        commits_behind: loaded.commits_behind,
        built_at_ms: Some(loaded.graph.meta.built_at_ms),
        results,
        elapsed_ms: millis(started.elapsed()),
    })
}
