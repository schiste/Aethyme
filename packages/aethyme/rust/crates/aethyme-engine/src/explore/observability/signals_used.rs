//! Corroboration between signals and signal counts.

use super::*;

pub(in crate::explore) fn explore_top_signals_used(
    answers: &[AnswerItem],
    nav_hints: &[AnswerItem],
    symbol_items: &[AnswerItem],
    text_items: &[AnswerItem],
    callsite_items: &[AnswerItem],
    surface_flow: &SurfaceFlowExploreEvidence,
) -> Vec<serde_json::Value> {
    let mut counts = std::collections::BTreeMap::new();
    if !answers.is_empty() {
        add_signal_count(&mut counts, "ranked_answer_candidates");
    }
    if !nav_hints.is_empty() {
        add_signal_count(&mut counts, "navigation_hints");
    }
    for item in answers
        .iter()
        .chain(nav_hints.iter())
        .chain(symbol_items.iter())
        .chain(text_items.iter())
        .chain(callsite_items.iter())
    {
        collect_answer_item_signals(item, &mut counts);
    }
    if !surface_flow.entrypoints.is_empty() {
        add_signal_count(&mut counts, "surface_flow_entrypoints");
    }
    if !surface_flow.surface_paths.is_empty() {
        add_signal_count(&mut counts, "surface_flow_paths");
    }
    if !surface_flow.credential_flows.is_empty() {
        add_signal_count(&mut counts, "surface_flow_credential_flows");
    }
    if !surface_flow.tests.is_empty() {
        add_signal_count(&mut counts, "surface_flow_behavior_tests");
    }
    signal_count_values(counts, 14)
}

pub(in crate::explore) fn collect_answer_item_signals(
    item: &AnswerItem,
    counts: &mut std::collections::BTreeMap<String, usize>,
) {
    match item.kind.as_str() {
        "anchor" | "anchor_area" => add_signal_count(counts, "graph_anchor"),
        "in_scope_file" | "in_scope_area" => add_signal_count(counts, "graph_scope"),
        "source_text_file" => add_signal_count(counts, "source_text_match"),
        "symbol_search_file" | "symbol_search" => add_signal_count(counts, "symbol_search_match"),
        "call_site_file" => add_signal_count(counts, "callsite_adjacency"),
        "filesystem_file" => add_signal_count(counts, "filesystem_filename_match"),
        _ => {}
    }
    collect_evidence_signals(&item.evidence, counts);
}

pub(in crate::explore) fn collect_evidence_signals(
    evidence: &serde_json::Value,
    counts: &mut std::collections::BTreeMap<String, usize>,
) {
    if let Some(source) = evidence.get("source").and_then(|value| value.as_str()) {
        match source {
            "source-text-search" => add_signal_count(counts, "source_text_match"),
            "task-localize.anchors" => add_signal_count(counts, "graph_anchor"),
            "task-localize.scope" => add_signal_count(counts, "graph_scope"),
            other => add_signal_count(counts, format!("evidence_source:{other}")),
        }
    }
    if evidence
        .get("line_refs")
        .and_then(|value| value.as_array())
        .is_some_and(|items| !items.is_empty())
    {
        add_signal_count(counts, "source_line_refs");
    }
    if evidence
        .get("matched_terms")
        .and_then(|value| value.as_array())
        .is_some_and(|items| items.len() >= 2)
    {
        add_signal_count(counts, "multi_term_source_text");
    }
    if evidence
        .get("matched_queries")
        .and_then(|value| value.as_array())
        .is_some_and(|items| !items.is_empty())
    {
        add_signal_count(counts, "symbol_name_match");
    }
    if evidence
        .get("matched_queries")
        .and_then(|value| value.as_array())
        .is_some_and(|items| items.len() >= 2)
    {
        add_signal_count(counts, "multi_query_symbol_match");
    }
    if evidence
        .get("symbols")
        .and_then(|value| value.as_array())
        .is_some_and(|items| !items.is_empty())
    {
        add_signal_count(counts, "callsite_or_symbol_rows");
    }
    if let Some(signals) = evidence
        .get("ranking_signals")
        .and_then(|value| value.as_array())
    {
        for signal in signals.iter().filter_map(|value| value.as_str()) {
            add_signal_count(counts, format!("ranking_signal:{signal}"));
        }
    }
    if let Some(symbol_evidence) = evidence.get("also_symbol_search") {
        collect_evidence_signals(symbol_evidence, counts);
    }
}
