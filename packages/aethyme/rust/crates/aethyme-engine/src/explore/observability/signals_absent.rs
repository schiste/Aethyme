//! Corroboration between signals and signal counts.

use super::*;

pub(in crate::explore) fn explore_top_signals_absent(
    request: &str,
    symbol_items: &[AnswerItem],
    text_items: &[AnswerItem],
    callsite_items: &[AnswerItem],
    surface_flow: &SurfaceFlowExploreEvidence,
    observability: &serde_json::Value,
) -> Vec<serde_json::Value> {
    let mut absent = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    if graph_freshness_status(observability) != Some("fresh") {
        push_absent_signal(
            &mut absent,
            &mut seen,
            "fresh_graph_store",
            "The redb graph store is missing, stale, or freshness could not be proven.",
        );
    }
    if surface_flow_relevant_for_request(request, surface_flow)
        && !surface_flow_complete_for_request(observability)
    {
        push_absent_signal(
            &mut absent,
            &mut seen,
            "complete_surface_flow_coverage",
            "The request depends on ingress/middleware/credential surfaces, but coverage is partial or unknown.",
        );
    }
    if symbol_items.is_empty() {
        push_absent_signal(
            &mut absent,
            &mut seen,
            "symbol_search_match",
            "No redb symbol candidates matched the bounded query set.",
        );
    } else if !has_multi_query_symbol_file(symbol_items) {
        push_absent_signal(
            &mut absent,
            &mut seen,
            "multi_query_symbol_match",
            "Symbol evidence matched only single request terms per file.",
        );
    }
    if text_items.is_empty() {
        push_absent_signal(
            &mut absent,
            &mut seen,
            "source_text_match",
            "No bounded source-text candidate matched enough request terms.",
        );
    }
    if !has_symbol_text_corroboration(symbol_items, text_items) {
        push_absent_signal(
            &mut absent,
            &mut seen,
            "symbol_text_corroboration",
            "No candidate file was confirmed by both multi-query symbol search and multi-term source text.",
        );
    }
    if callsite_items.is_empty() {
        push_absent_signal(
            &mut absent,
            &mut seen,
            "callsite_adjacency",
            "No caller/callee expansion evidence was emitted for the ranked symbols.",
        );
    }
    absent.into_iter().take(14).collect()
}

pub(in crate::explore) fn push_absent_signal(
    absent: &mut Vec<serde_json::Value>,
    seen: &mut std::collections::BTreeSet<String>,
    signal: &str,
    reason: &str,
) {
    if seen.insert(signal.to_string()) {
        absent.push(serde_json::json!({
            "signal": signal,
            "reason": reason,
        }));
    }
}
