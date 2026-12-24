//! Corroboration between signals and signal counts.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(in crate::explore) fn explore_degraded_ranking_reasons(
    request: &str,
    trust_policy: &TrustPolicy,
    answers: &[AnswerItem],
    nav_hints: &[AnswerItem],
    symbol_items: &[AnswerItem],
    text_items: &[AnswerItem],
    callsite_items: &[AnswerItem],
    surface_flow: &SurfaceFlowExploreEvidence,
    observability: &serde_json::Value,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if answers.is_empty() && nav_hints.is_empty() {
        push_unique_reason(&mut reasons, "no_ranked_candidates");
    } else if !trust_policy.safe_to_use_as_answer {
        push_unique_reason(
            &mut reasons,
            "navigation_only_without_authoritative_evidence",
        );
    }
    if !trust_policy.safe_to_use_as_answer
        && !has_symbol_text_corroboration(symbol_items, text_items)
    {
        push_unique_reason(&mut reasons, "missing_symbol_text_corroboration");
    }
    if !trust_policy.safe_to_use_as_answer && symbol_items.is_empty() {
        push_unique_reason(&mut reasons, "missing_symbol_search_evidence");
    }
    if !trust_policy.safe_to_use_as_answer && text_items.is_empty() {
        push_unique_reason(&mut reasons, "missing_source_text_evidence");
    }
    if !trust_policy.safe_to_use_as_answer && callsite_items.is_empty() {
        push_unique_reason(&mut reasons, "missing_callsite_evidence");
    }
    if !surface_flow.coverage_missing.is_empty() {
        push_unique_reason(&mut reasons, "surface_flow_task_coverage_missing");
    }
    match graph_freshness_status(observability) {
        Some("fresh") => {}
        Some(status) => push_unique_reason(&mut reasons, format!("graph_store_{status}")),
        None => push_unique_reason(&mut reasons, "graph_store_status_unknown"),
    }
    if surface_flow_relevant_for_request(request, surface_flow)
        && !surface_flow_complete_for_request(observability)
    {
        push_unique_reason(&mut reasons, "surface_flow_coverage_not_complete_enough");
    }
    reasons
}

pub(in crate::explore) fn push_unique_reason(reasons: &mut Vec<String>, reason: impl Into<String>) {
    let reason = reason.into();
    if !reasons.iter().any(|existing| existing == &reason) {
        reasons.push(reason);
    }
}
