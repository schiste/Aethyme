//! Corroboration between signals and signal counts.

use super::*;

pub(in crate::explore) fn explore_observability_readiness(
    request: &str,
    trust_policy: &TrustPolicy,
    top_signals_used: &[serde_json::Value],
    degraded_reasons: &[String],
    surface_flow: &SurfaceFlowExploreEvidence,
    observability: &serde_json::Value,
) -> serde_json::Value {
    let graph_status = graph_freshness_status(observability).unwrap_or("unknown");
    let graph_fresh = graph_status == "fresh";
    let surface_status = surface_flow_status(observability).unwrap_or("unknown");
    let surface_relevant = surface_flow_relevant_for_request(request, surface_flow);
    let surface_complete = surface_flow_complete_for_request(observability);
    let complete_enough = if surface_relevant {
        surface_complete
    } else {
        graph_status != "missing"
    };
    let explainable = !top_signals_used.is_empty();
    let answer_safe_after_observability =
        trust_policy.safe_to_use_as_answer && graph_fresh && complete_enough && explainable;
    let navigation_only_after_observability =
        trust_policy.safe_to_use_as_navigation && !answer_safe_after_observability;
    let status = if answer_safe_after_observability {
        "answer_safe"
    } else if navigation_only_after_observability {
        "navigation_only"
    } else {
        "degraded"
    };

    serde_json::json!({
        "status": status,
        "fresh_enough": graph_fresh,
        "complete_enough": complete_enough,
        "surface_flow_relevant": surface_relevant,
        "surface_flow_complete": surface_complete,
        "explainable": explainable,
        "answer_safe_by_evidence": trust_policy.safe_to_use_as_answer,
        "answer_safe_after_observability": answer_safe_after_observability,
        "navigation_only_after_observability": navigation_only_after_observability,
        "graph_freshness_status": graph_status,
        "surface_flow_graph_status": surface_status,
        "degraded_reasons": degraded_reasons,
    })
}

pub(in crate::explore) fn graph_freshness_status(
    observability: &serde_json::Value,
) -> Option<&str> {
    observability
        .get("graph_freshness")
        .or_else(|| observability.get("graph_store"))
        .and_then(|value| value.get("status"))
        .and_then(|value| value.as_str())
}

pub(in crate::explore) fn surface_flow_status(observability: &serde_json::Value) -> Option<&str> {
    observability
        .get("surface_flow_graph")
        .and_then(|value| value.get("status"))
        .and_then(|value| value.as_str())
}
