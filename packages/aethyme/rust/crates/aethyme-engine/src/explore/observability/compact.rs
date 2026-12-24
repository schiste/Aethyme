//! Corroboration between signals and signal counts.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(in crate::explore) fn compact_explore_observability(
    observability: serde_json::Value,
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
    let enriched = enrich_explore_observability(
        observability,
        request,
        trust_policy,
        degraded_reasons,
        answers,
        nav_hints,
        symbol_items,
        text_items,
        callsite_items,
        surface_flow,
    );
    let mut compact = serde_json::Map::new();
    if let Some(value) = enriched.get("knowledge_coverage").cloned() {
        compact.insert("knowledge_coverage".into(), value);
    }
    if let Some(value) = enriched.get("graph_store").cloned() {
        compact.insert("graph_store".into(), value);
    }
    if let Some(value) = enriched.get("surface_flow_graph") {
        compact.insert(
            "surface_flow_graph".into(),
            compact_surface_flow_graph(value),
        );
    }
    if let Some(value) = enriched.get("answer_safety").cloned() {
        compact.insert("answer_safety".into(), value);
    }
    if let Some(value) = enriched.get("readiness").cloned() {
        compact.insert("readiness".into(), value);
    }
    if let Some(value) = enriched.get("ranking_explainability") {
        compact.insert(
            "ranking_explainability".into(),
            compact_ranking_explainability(value),
        );
    }
    compact.insert("output_profile".into(), serde_json::json!("agent_compact"));
    compact.insert(
        "full_observability_hint".into(),
        serde_json::json!("rerun with --detail full --show-observability"),
    );
    serde_json::Value::Object(compact)
}

pub(in crate::explore) fn compact_surface_flow_graph(
    value: &serde_json::Value,
) -> serde_json::Value {
    let mut compact = serde_json::Map::new();
    for key in [
        "schema_version",
        "status",
        "source_of_truth",
        "derived_query_artifact",
        "source_path_count_scanned",
        "indexed_path_count_scanned",
        "semantic_fragment_hit_count",
        "source_scan_truncated",
        "indexed_scan_truncated",
        "indexed_languages",
        "indexed_frameworks",
        "surface_type_count",
        "source_present_surface_count",
        "covered_surface_count",
    ] {
        if let Some(child) = value.get(key).cloned() {
            compact.insert(key.to_string(), child);
        }
    }
    if let Some(coverage) = value.get("coverage") {
        compact.insert("coverage".into(), compact_surface_flow_coverage(coverage));
    }
    if let Some(missing) = value.get("missing_expected_surfaces") {
        compact.insert(
            "missing_expected_surfaces".into(),
            compact_missing_expected_surfaces(missing),
        );
    }
    serde_json::Value::Object(compact)
}

pub(in crate::explore) fn compact_surface_flow_coverage(
    value: &serde_json::Value,
) -> serde_json::Value {
    let mut compact = serde_json::Map::new();
    if let Some(entries) = value.as_object() {
        for (surface_type, entry) in entries {
            let mut surface = serde_json::Map::new();
            for key in ["label", "source_present", "indexed", "status"] {
                if let Some(child) = entry.get(key).cloned() {
                    surface.insert(key.to_string(), child);
                }
            }
            compact.insert(surface_type.clone(), serde_json::Value::Object(surface));
        }
    }
    serde_json::Value::Object(compact)
}

pub(in crate::explore) fn compact_missing_expected_surfaces(
    value: &serde_json::Value,
) -> serde_json::Value {
    let Some(items) = value.as_array() else {
        return serde_json::json!([]);
    };
    serde_json::Value::Array(
        items
            .iter()
            .take(AGENT_OUTPUT_MAX_MISSING_SURFACES)
            .map(|item| {
                let mut surface = serde_json::Map::new();
                for key in ["surface_type", "label"] {
                    if let Some(child) = item.get(key).cloned() {
                        surface.insert(key.to_string(), child);
                    }
                }
                serde_json::Value::Object(surface)
            })
            .collect(),
    )
}
