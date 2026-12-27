//! Stating the size of the output inside the output.

use super::*;

/// One eval-json item, key order matching `_dead_code_eval_item`.
pub(super) fn eval_item_json(candidate: &Value) -> String {
    let function = candidate.get("function").cloned().unwrap_or(Value::Null);
    let evidence = candidate.get("evidence").cloned().unwrap_or(Value::Null);
    let get = |v: &Value, key: &str| v.get(key).cloned().unwrap_or(Value::Null);
    let get_list = |v: &Value, key: &str| {
        v.get(key)
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()))
    };
    format!(
        "{{\"function_name\":{},\"defined_in\":{},\"status\":{},\"external_callers\":{},\"internal_callers\":{},\"evidence\":{{\"searched_roots\":{},\"external_callers\":{},\"internal_callers\":{},\"docs_config_references\":{},\"ambiguity\":{}}},\"confidence\":{},\"reason\":{}}}",
        jstr(&get(&function, "name")),
        jstr(&get(&function, "defined_in")),
        jstr(&get(candidate, "status")),
        jstr(&get_list(&evidence, "external_callers")),
        jstr(&get_list(&evidence, "internal_callers")),
        jstr(&get_list(&evidence, "searched_roots")),
        jstr(&get_list(&evidence, "external_callers")),
        jstr(&get_list(&evidence, "internal_callers")),
        jstr(&get_list(&evidence, "docs_config_references")),
        jstr(&get_list(candidate, "ambiguity")),
        jstr(&get(candidate, "confidence")),
        jstr(&get(candidate, "rationale")),
    )
}

/// The observability block, key order matching the Python original;
/// freshness/engine fields are the sanctioned store/binary-backed
/// reinterpretation.
pub(super) fn observability_json(
    repo: &std::path::Path,
    scope: &str,
    roots: &[String],
    boundary: &str,
    include_methods: bool,
    output_format: &str,
    answer: &Value,
) -> String {
    let store = repo.join(".aethyme").join("graph_store.redb");
    let rust_obs = answer.get("observability").cloned().unwrap_or(Value::Null);
    let get_obj = |key: &str| {
        rust_obs
            .get(key)
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()))
    };
    let binary = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    format!(
        "{{\"command\":\"analyze dead-code\",\"repo_path\":{},\"scope\":{},\"boundary\":{},\"roots\":{},\"include_methods\":{},\"output_format\":{},\"index_freshness\":{{\"status\":\"store_backed\",\"graph_store_present\":{},\"graph_store_path\":{}}},\"engine\":{{\"runtime\":\"native\",\"binary_path\":{},\"version\":{}}},\"graph_fact_count\":{{\"graph\":{},\"facts\":{}}},\"confidence_summary\":{},\"degraded_reasons\":{},\"failure_reason\":null,\"output_size_bytes\":null}}",
        jstr(&Value::String(repo.display().to_string())),
        jstr(&Value::String(scope.to_string())),
        jstr(&Value::String(boundary.to_string())),
        serde_json::to_string(roots).unwrap_or_else(|_| "[]".to_string()),
        include_methods,
        jstr(&Value::String(output_format.to_string())),
        store.is_file(),
        jstr(&Value::String(store.display().to_string())),
        jstr(&Value::String(binary)),
        jstr(&Value::String(env!("CARGO_PKG_VERSION").to_string())),
        jstr(&get_obj("graph_counts")),
        jstr(&get_obj("fact_counts")),
        jstr(&get_obj("confidence_summary")),
        jstr(
            &rust_obs
                .get("degraded_reasons")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()))
        ),
    )
}
