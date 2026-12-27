//! Observability and answer items of a usage-boundary response.

use super::*;

pub(super) fn usage_boundary_observability(
    mut observability: serde_json::Value,
    trust_policy: &TrustPolicy,
    degraded_reasons: &[String],
    analyzer_observability: &crate::model::analysis::DeadCodeObservability,
    answer_count: usize,
    excluded_count: usize,
) -> serde_json::Value {
    let graph_status = observability
        .get("graph_freshness")
        .or_else(|| observability.get("graph_store"))
        .and_then(|value| value.get("status"))
        .and_then(|value| value.as_str())
        .unwrap_or("unknown")
        .to_string();
    let surface_flow_status = observability
        .get("surface_flow_graph")
        .and_then(|value| value.get("status"))
        .and_then(|value| value.as_str())
        .unwrap_or("unknown")
        .to_string();
    let fresh_enough = graph_status == "fresh";
    let complete_enough = fresh_enough
        && !degraded_reasons.iter().any(|reason| {
            reason.contains("budget_exceeded")
                || reason.contains("redb_")
                || reason.contains("search_root_missing")
        });
    let explainable = answer_count > 0
        || excluded_count > 0
        || analyzer_observability.fact_counts.public_functions > 0;
    let answer_safe_after_observability =
        trust_policy.safe_to_use_as_answer && complete_enough && explainable;
    let navigation_only_after_observability =
        trust_policy.safe_to_use_as_navigation && !answer_safe_after_observability;
    let mode = if answer_safe_after_observability {
        "answer_safe"
    } else if navigation_only_after_observability {
        "navigation_only"
    } else {
        "failed"
    };

    let mut top_signals_used = vec![
        serde_json::json!({"signal": "usage_boundary_analyzer", "count": 1}),
        serde_json::json!({"signal": "redb_seed_discovery", "count": analyzer_observability.fact_counts.public_functions}),
        serde_json::json!({"signal": "source_text_usage_scan", "count": analyzer_observability.fact_counts.usage_facts}),
    ];
    if analyzer_observability.fact_counts.docs_config_references > 0 {
        top_signals_used.push(serde_json::json!({
            "signal": "docs_config_references",
            "count": analyzer_observability.fact_counts.docs_config_references,
        }));
    }
    if analyzer_observability.fact_counts.external_callers > 0 {
        top_signals_used.push(serde_json::json!({
            "signal": "external_caller_evidence",
            "count": analyzer_observability.fact_counts.external_callers,
        }));
    }
    if analyzer_observability.fact_counts.internal_callers > 0 {
        top_signals_used.push(serde_json::json!({
            "signal": "internal_caller_evidence",
            "count": analyzer_observability.fact_counts.internal_callers,
        }));
    }

    let mut top_signals_absent = Vec::new();
    if !fresh_enough {
        top_signals_absent.push(serde_json::json!({
            "signal": "fresh_graph_store",
            "reason": "The redb graph store is missing, stale, or freshness could not be proven.",
        }));
    }
    if analyzer_observability.fact_counts.external_callers == 0 {
        top_signals_absent.push(serde_json::json!({
            "signal": "external_caller_evidence",
            "reason": "No external caller evidence was found for the analyzed scope.",
        }));
    }
    if analyzer_observability.fact_counts.docs_config_references == 0 {
        top_signals_absent.push(serde_json::json!({
            "signal": "docs_config_references",
            "reason": "No docs/config references were found for the analyzed symbols.",
        }));
    }
    if degraded_reasons
        .iter()
        .any(|reason| reason.contains("budget_exceeded"))
    {
        top_signals_absent.push(serde_json::json!({
            "signal": "complete_usage_scan",
            "reason": "The usage-boundary analyzer reported a budget-exceeded degradation.",
        }));
    }

    if let Some(obj) = observability.as_object_mut() {
        obj.insert(
            "usage_boundary_analyzer".into(),
            serde_json::json!({
                "graph_counts": analyzer_observability.graph_counts,
                "fact_counts": analyzer_observability.fact_counts,
                "confidence_summary": analyzer_observability.confidence_summary,
                "degraded_reasons": degraded_reasons,
            }),
        );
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
        obj.insert(
            "readiness".into(),
            serde_json::json!({
                "status": mode,
                "fresh_enough": fresh_enough,
                "complete_enough": complete_enough,
                "surface_flow_relevant": false,
                "surface_flow_complete": true,
                "explainable": explainable,
                "answer_safe_by_evidence": trust_policy.safe_to_use_as_answer,
                "answer_safe_after_observability": answer_safe_after_observability,
                "navigation_only_after_observability": navigation_only_after_observability,
                "graph_freshness_status": graph_status,
                "surface_flow_graph_status": surface_flow_status,
                "degraded_reasons": degraded_reasons,
            }),
        );
    }

    observability
}

pub(super) fn candidate_to_answer_item(c: &DeadCodeCandidate) -> AnswerItem {
    let status = match c.status {
        AnswerStatus::Unused => "Unused",
        AnswerStatus::Ambiguous => "Ambiguous",
        AnswerStatus::Used => "Used",
    };
    AnswerItem {
        kind: "unused_function".into(),
        target: c.function.name.clone(),
        path: Some(c.function.defined_in.clone()),
        status: status.into(),
        confidence: c.confidence as f64,
        reason: c.rationale.clone(),
        role: "removal_candidate".into(),
        evidence: serde_json::json!({
            "source": "usage-boundary-analyzer",
            "function": {
                "name": c.function.name,
                "file": c.function.defined_in,
                "line": c.function.line,
                "qualified_name": c.function.qualified_name,
                "language": c.function.language,
            },
            "internal_callers": c.evidence.internal_callers,
            "external_callers": c.evidence.external_callers,
            "docs_config_references": c.evidence.docs_config_references,
            "ambiguity": c.ambiguity,
        }),
    }
}

pub(super) fn candidate_to_value(c: &DeadCodeCandidate) -> serde_json::Value {
    serde_json::json!({
        "kind": "used_function",
        "function_name": c.function.name,
        "defined_in": c.function.defined_in,
        "status": match c.status {
            AnswerStatus::Unused => "Unused",
            AnswerStatus::Ambiguous => "Ambiguous",
            AnswerStatus::Used => "Used",
        },
        "confidence": c.confidence,
        "rationale": c.rationale,
        "internal_callers": c.evidence.internal_callers,
        "external_callers": c.evidence.external_callers,
    })
}
