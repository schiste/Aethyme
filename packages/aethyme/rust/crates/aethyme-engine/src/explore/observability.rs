//! Explore observability: enrichment, compaction, ranking explainability,
//! degraded-ranking reasons and readiness.

use super::*;

mod compact;
mod compact_ranking;
mod corroboration;
mod degraded;
mod readiness;
mod signals_absent;
mod signals_used;
mod surface_flow;
pub(super) use compact::compact_explore_observability;
pub(super) use compact_ranking::compact_ranking_explainability;
pub(super) use corroboration::{
    add_signal_count, has_multi_query_symbol_file, has_symbol_text_corroboration,
    signal_count_values,
};
pub(super) use degraded::explore_degraded_ranking_reasons;
pub(super) use readiness::{
    explore_observability_readiness, graph_freshness_status, surface_flow_status,
};
pub(super) use signals_absent::explore_top_signals_absent;
pub(super) use signals_used::explore_top_signals_used;
pub(super) use surface_flow::{
    surface_flow_complete_for_request, surface_flow_relevant_for_request,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn enrich_explore_observability(
    mut observability: serde_json::Value,
    request: &str,
    trust_policy: &TrustPolicy,
    degraded_reasons: &[String],
    answers: &[AnswerItem],
    nav_hints: &[AnswerItem],
    symbol_items: &[AnswerItem],
    text_items: &[AnswerItem],
    callsite_items: &[AnswerItem],
    surface_flow: &SurfaceFlowExploreEvidence,
) -> serde_json::Value {
    let started = crate::phase_spans::coverage::enabled().then(std::time::Instant::now);
    let top_signals_used = explore_top_signals_used(
        answers,
        nav_hints,
        symbol_items,
        text_items,
        callsite_items,
        surface_flow,
    );
    let top_signals_absent = explore_top_signals_absent(
        request,
        symbol_items,
        text_items,
        callsite_items,
        surface_flow,
        &observability,
    );
    let readiness = explore_observability_readiness(
        request,
        trust_policy,
        &top_signals_used,
        degraded_reasons,
        surface_flow,
        &observability,
    );
    let answer_safe_after_observability = readiness
        .get("answer_safe_after_observability")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let navigation_only_after_observability = readiness
        .get("navigation_only_after_observability")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let mode = if answer_safe_after_observability {
        "answer_safe"
    } else if navigation_only_after_observability {
        "navigation_only"
    } else {
        "failed"
    };

    if let Some(obj) = observability.as_object_mut() {
        if let Some(started) = started {
            let outcome = if degraded_reasons.is_empty() {
                "succeeded"
            } else {
                "partial"
            };
            obj.insert(
                "knowledge_coverage".into(),
                crate::phase_spans::coverage::sample(
                    "explore",
                    outcome,
                    "",
                    started.elapsed().as_millis() as u64,
                    true,
                    0,
                ),
            );
        }
        obj.insert(
            "ranking_explainability".into(),
            serde_json::json!({
                "degraded_ranking_reasons": degraded_reasons,
                "top_signals_used": top_signals_used,
                "top_signals_absent": top_signals_absent,
            }),
        );
        obj.insert(
            "answer_safety".into(),
            serde_json::json!({
                "mode": mode,
                "answer_safe_by_evidence": trust_policy.safe_to_use_as_answer,
                "answer_safe_after_observability": answer_safe_after_observability,
                "navigation_only_after_observability": navigation_only_after_observability,
                "trust_policy": trust_policy.trust_policy,
                "evidence_level": trust_policy.evidence_level,
                "reason": trust_policy.reason,
            }),
        );
        obj.insert("readiness".into(), readiness);
    }

    observability
}
