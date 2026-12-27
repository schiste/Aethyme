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

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn item(kind: &str, evidence: Value) -> AnswerItem {
        AnswerItem {
            kind: kind.into(),
            target: "t".into(),
            path: Some("t".into()),
            status: "candidate".into(),
            confidence: 0.5,
            reason: "r".into(),
            role: "candidate".into(),
            evidence,
        }
    }

    fn names(signals: &[Value]) -> Vec<(&str, u64)> {
        signals
            .iter()
            .map(|s| {
                (
                    s["signal"].as_str().unwrap(),
                    s["count"].as_u64().unwrap_or(0),
                )
            })
            .collect()
    }

    #[test]
    fn each_kind_and_each_piece_of_evidence_is_counted() {
        let answers = [
            item("anchor", json!({"source": "task-localize.anchors"})),
            item("in_scope_file", json!({"source": "task-localize.scope"})),
            item(
                "source_text_file",
                json!({"source": "source-text-search", "line_refs": [1], "matched_terms": [1, 2]}),
            ),
            item(
                "symbol_search_file",
                json!({"source": "elsewhere", "matched_queries": [1, 2], "ranking_signals": ["exact"]}),
            ),
            item("call_site_file", json!({"symbols": [1]})),
            item(
                "filesystem_file",
                json!({"also_symbol_search": {"matched_queries": [1]}}),
            ),
            item("other", json!({"line_refs": []})),
        ];
        let used = explore_top_signals_used(
            &answers,
            &[],
            &[],
            &[],
            &[],
            &SurfaceFlowExploreEvidence::default(),
        );
        let used = names(&used);
        for expected in [
            ("ranked_answer_candidates", 1),
            ("graph_anchor", 2),
            ("graph_scope", 2),
            ("source_text_match", 2),
            ("symbol_search_match", 1),
            ("symbol_name_match", 2),
            ("multi_query_symbol_match", 1),
            ("ranking_signal:exact", 1),
            ("evidence_source:elsewhere", 1),
        ] {
            assert!(used.contains(&expected), "{expected:?} in {used:?}");
        }
        assert!(used.iter().all(|(name, _)| *name != "navigation_hints"));
    }

    #[test]
    fn absent_signals_are_what_the_evidence_lacks() {
        let absent = |symbols: &[AnswerItem], text: &[AnswerItem], status: &str| {
            let signals = explore_top_signals_absent(
                "plain request",
                symbols,
                text,
                &[],
                &SurfaceFlowExploreEvidence::default(),
                &json!({"graph_freshness": {"status": status}}),
            );
            signals
                .iter()
                .map(|s| s["signal"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            absent(&[], &[], "stale"),
            [
                "fresh_graph_store",
                "symbol_search_match",
                "source_text_match",
                "symbol_text_corroboration",
                "callsite_adjacency",
            ]
        );
        let single = [item("symbol_search_file", json!({"matched_queries": [1]}))];
        let text = [item("source_text_file", json!({}))];
        assert_eq!(
            absent(&single, &text, "fresh"),
            [
                "multi_query_symbol_match",
                "symbol_text_corroboration",
                "callsite_adjacency",
            ]
        );
    }
}
