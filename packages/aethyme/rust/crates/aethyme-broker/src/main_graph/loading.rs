//! Loading the current map and saying how current it is.

use super::*;

/// Resolve and read the current map from any worktree. `Ok(None)` when no
/// generation has been built yet.
pub fn load_main_graph(start: &Path) -> Result<Option<LoadedMainGraph>, String> {
    let locator = {
        let _span = phase_telemetry::span("main_graph_related_resolve");
        locate(start)?
    };
    load_for(locator)
}

/// [`load_main_graph`] for an already located repository.
pub fn load_for(locator: Locator) -> Result<Option<LoadedMainGraph>, String> {
    let loaded = {
        let _span = phase_telemetry::span("main_graph_related_load");
        MainGraph::load_current(&locator.root)
            .map_err(|error| format!("cannot read the main import map: {error}"))?
    };
    let Some((graph, map)) = loaded else {
        return Ok(None);
    };
    MainGraph::touch_last_used(&locator.root);
    let (tracking_ref, tracking_commit) = match tracking(&locator.repo) {
        Some((name, commit)) => (Some(name), Some(commit)),
        None => (None, None),
    };
    let commits_behind = tracking_commit
        .as_deref()
        .and_then(|tracked| commits_behind(&locator.repo, &graph.meta.commit, tracked));
    Ok(Some(LoadedMainGraph {
        graph,
        map,
        tracking_ref,
        tracking_commit,
        commits_behind,
        repo: locator.repo,
        root: locator.root,
    }))
}

/// `as of main@<sha12>, N commits behind origin/main`.
pub fn label(loaded: &LoadedMainGraph) -> String {
    let branch = loaded
        .graph
        .meta
        .tracking_ref
        .rsplit('/')
        .next()
        .unwrap_or("main");
    let short = &loaded.graph.meta.commit[..12.min(loaded.graph.meta.commit.len())];
    match (loaded.commits_behind, loaded.tracking_ref.as_deref()) {
        (Some(1), Some(tracking)) => format!("as of {branch}@{short}, 1 commit behind {tracking}"),
        (Some(behind), Some(tracking)) => {
            format!("as of {branch}@{short}, {behind} commits behind {tracking}")
        }
        _ => format!("as of {branch}@{short}, distance to the fetched default branch unknown"),
    }
}
