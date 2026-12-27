//! The graph-backed Explore path: the orchestration entry point and the
//! redb reads (task localization, symbol batch, Surface/Flow evidence) it
//! feeds into response building.

use super::*;

mod lookup;
mod surface_flow;
pub(super) use lookup::{symbol_batch_redb, task_localize_redb};
pub(super) use surface_flow::surface_flow_evidence_redb;

/// Run an explore intent with explicit intent selection.
///
/// `task_localization` is the read-only default ("where is X?").
/// `behavior_localization` is for change-tasks ("what do I edit to
/// make X happen?") — wider param defaults, otherwise same path.
pub fn explore_with_intent(
    repo: &Path,
    request: &str,
    intent: Intent,
    intent_source: IntentSource,
    params: &ExploreParams,
) -> Result<ExploreResponse, ExploreError> {
    let started = std::time::Instant::now();
    let mut effective_params = params.clone();
    // Order: detail widening first (compact → standard/full caps),
    // then intent overrides (behavior_localization wider than
    // task_localization). Intent overrides apply MIN-bound semantics
    // — they widen but never shrink — so order is fine either way,
    // but doing detail first feels like the user-visible flag should
    // dominate.
    let detail = effective_params.detail;
    detail.apply_param_widening(&mut effective_params);
    intent.apply_param_defaults(&mut effective_params);
    let params = &effective_params;

    let discovery_started = std::time::Instant::now();
    let canonical_repo = repo
        .canonicalize()
        .map_err(|e| ExploreError::EngineAnalyzer(format!("canonicalize repo: {e}")))?;
    let repository_discovery_elapsed_us = discovery_started.elapsed().as_micros();
    let store_started = std::time::Instant::now();
    let store = GraphStore::open_read_only(&canonical_repo).map_err(graph_store_explore_error)?;
    let graph_store_open_elapsed_us = store_started.elapsed().as_micros();
    let observability = graph_store_observability(&canonical_repo);
    let query_started = std::time::Instant::now();

    // 1. Graph-derived view (anchors + scope + next).
    let view = task_localize_redb(&store, request)?;

    // 2. Symbol-search evidence. If a local store read fails after the
    //    task view has succeeded, keep going with anchors/text evidence
    //    rather than block the whole request.
    //    Symbol search takes the first `max_symbol_queries` request
    //    terms; source-text search (step 3) uses the full list.
    let request_terms = extract_symbol_queries(request);
    let symbol_queries =
        request_terms[..request_terms.len().min(params.max_symbol_queries)].to_vec();
    let symbol_matches = if symbol_queries.is_empty() {
        SymbolBatchResults::default()
    } else {
        symbol_batch_redb(&store, &symbol_queries, params.max_symbol_results).unwrap_or_default()
    };

    // 3. Source-text evidence. Runs ripgrep client-side against the repo
    //    filesystem; doesn't need redb. Tolerates ripgrep absence:
    //    we degrade to symbol-only without failing the request.
    let text_terms = request_terms;
    let text_items = text_search::source_text_files(
        &canonical_repo,
        &text_terms,
        params.max_text_files,
        params.max_text_line_refs,
    );
    let surface_flow = surface_flow_evidence_redb(&store, request, &symbol_queries, &text_terms);

    // 4. Filename-token matches. These are navigation_hints, not
    //    answers — a filename match alone is a "look here next"
    //    signal, not authoritative. Catches the case where the
    //    canonical file's NAME contains the request terms but its
    //    symbols don't (e.g. `suppliers_grader.py` for "find
    //    suppliers grader" — its functions are named
    //    `_default_graders` etc).
    let filename_items =
        filename_token_matches(&canonical_repo, &symbol_queries, params.max_filename_hints);

    // 5. Callsite expansion. For each strong symbol hit, look up
    //    its incoming redb `calls` adjacency and emit `call_site_file`
    //    AnswerItems for the caller files. This is the deepest evidence
    //    layer: not "this file defines X" but "these files actually call
    //    X." A file appearing in BOTH symbol matches AND
    //    someone-else's-callsite is the strongest cross-corroboration we
    //    produce without running tests. Store read failure here degrades
    //    silently, matching the old evidence-layer tolerance.
    let callsite_items = compute_callsite_files(
        &store,
        &symbol_matches,
        params.max_callsite_symbols,
        params.max_callsite_results,
    )
    .unwrap_or_default();

    let query_execution_elapsed_us = query_started.elapsed().as_micros();
    let mut response = build_response_with_surface_flow(
        request,
        intent,
        intent_source,
        &view,
        &symbol_matches,
        &text_items,
        &filename_items,
        &callsite_items,
        &surface_flow,
        params,
        observability,
    );
    if let Some(serde_json::Value::Object(observability)) = response.observability.as_mut() {
        observability.insert(
            "performance".into(),
            serde_json::json!({
                "repository_discovery_elapsed_us": repository_discovery_elapsed_us,
                "graph_store_open_elapsed_us": graph_store_open_elapsed_us,
                "query_execution_elapsed_us": query_execution_elapsed_us,
                "total_elapsed_us": started.elapsed().as_micros(),
                "store_bytes": std::fs::metadata(GraphStore::final_path(&canonical_repo))
                    .ok()
                    .map(|metadata| metadata.len()),
                "peak_memory_bytes": aethyme_graph_storage::peak_memory_bytes(),
            }),
        );
    }
    Ok(response)
}

#[derive(Debug, Default)]
pub(super) struct SymbolBatchResults {
    /// Original query order — preserves user-intent order across the
    /// alphabetical BTreeMap iteration.
    pub(super) query_order: Vec<String>,
    pub(super) by_query: std::collections::BTreeMap<String, Vec<SymbolHit>>,
}

#[derive(Debug, Clone)]
pub(super) struct SymbolHit {
    pub(super) name: String,
    pub(super) kind: String,
    pub(super) file: String,
    pub(super) line: u64,
    pub(super) score: i64,
}

#[derive(Debug, Default)]
pub(super) struct SurfaceFlowExploreEvidence {
    pub(super) entrypoints: Vec<SurfaceFlowCandidate>,
    pub(super) surface_paths: Vec<SurfacePathCandidate>,
    pub(super) credential_flows: Vec<SurfaceFlowCandidate>,
    pub(super) tests: Vec<NodeDisplay>,
    pub(super) coverage_missing: Vec<String>,
}
