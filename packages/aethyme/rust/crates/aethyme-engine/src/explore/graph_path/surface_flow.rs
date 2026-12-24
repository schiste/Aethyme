//! Task localization and symbol lookups against the graph store.

use super::*;

pub(in crate::explore) fn surface_flow_evidence_redb(
    store: &ReadOnlyGraphStore,
    request: &str,
    symbol_queries: &[String],
    text_terms: &[String],
) -> SurfaceFlowExploreEvidence {
    let tokens = surface_flow_query_tokens(symbol_queries, text_terms);
    if tokens.is_empty() || !should_query_surface_flow(&tokens) {
        return SurfaceFlowExploreEvidence::default();
    }

    let mut evidence = SurfaceFlowExploreEvidence::default();
    if let Ok(entrypoints) = store.entrypoints_for_task(&tokens) {
        evidence.entrypoints = entrypoints;
    }
    if let Ok(surface_paths) = store.surface_paths_for_behavior(&tokens) {
        evidence.surface_paths = surface_paths;
    }
    if let Ok(credential_flows) = store.credential_flow_candidates(&tokens) {
        evidence.credential_flows = credential_flows;
    }
    if let Ok(coverage) = store.coverage_for_task_class(request) {
        evidence.tests = coverage.tests;
        evidence.coverage_missing = coverage.missing;
    }
    evidence
}

pub(in crate::explore) fn surface_flow_query_tokens(
    symbol_queries: &[String],
    text_terms: &[String],
) -> Vec<String> {
    let mut tokens = Vec::new();
    for token in symbol_queries.iter().chain(text_terms.iter()) {
        push_unique_token(&mut tokens, token);
    }
    tokens.truncate(16);
    tokens
}

pub(in crate::explore) fn push_unique_token(tokens: &mut Vec<String>, token: &str) {
    let normalized = token.trim().to_ascii_lowercase();
    if normalized.len() < 3 {
        return;
    }
    if !tokens.iter().any(|existing| existing == &normalized) {
        tokens.push(normalized);
    }
}

pub(in crate::explore) fn should_query_surface_flow(tokens: &[String]) -> bool {
    tokens.iter().any(|token| {
        contains_any_text(
            token,
            &[
                "auth",
                "credential",
                "entrypoint",
                "middleware",
                "proxy",
                "route",
                "surface",
                "token",
                "webhook",
                "worker",
            ],
        )
    })
}
