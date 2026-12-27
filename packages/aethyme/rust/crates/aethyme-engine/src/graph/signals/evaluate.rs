//! Scores and levels.

use super::*;

pub fn evaluate_graph_signals(map: &RepositoryMap) -> GraphSignals {
    GraphSignals {
        boundary_clarity: boundary_clarity(map),
        entrypoint_clarity: entrypoint_clarity(map),
        config_hygiene: config_hygiene(map),
        hidden_coupling: hidden_coupling(map),
        parser_visibility: parser_visibility(map),
    }
}

pub fn evaluate_graph_signals_redb(
    store: &ReadOnlyGraphStore,
) -> Result<GraphSignals, GraphStoreError> {
    let overview = store.overview_v2(signal_overview_limits())?;
    let ctx = RedbSignalContext {
        files: overview.files,
        areas: store.list_areas(None)?,
        functions: overview.functions,
        classes: overview.classes,
        configs: overview.configs,
        edges: store.all_edges()?,
    };
    Ok(GraphSignals {
        boundary_clarity: boundary_clarity_redb(&ctx),
        entrypoint_clarity: entrypoint_clarity_redb(&ctx),
        config_hygiene: config_hygiene_redb(&ctx),
        hidden_coupling: hidden_coupling_redb(&ctx),
        parser_visibility: parser_visibility_redb(&ctx),
    })
}

fn signal_overview_limits() -> OverviewV2Limits {
    OverviewV2Limits {
        area_limit: usize::MAX,
        directory_limit: 0,
        entrypoint_limit: usize::MAX,
        risk_limit: 0,
        file_limit: usize::MAX,
        function_limit: usize::MAX,
        class_limit: usize::MAX,
        doc_limit: 0,
        config_limit: usize::MAX,
        surface_limit: usize::MAX,
        unresolved_limit: 0,
    }
}
