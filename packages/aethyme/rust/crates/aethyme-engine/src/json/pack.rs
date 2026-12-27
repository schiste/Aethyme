//! Blast radius and activation.

use super::*;

pub fn context_pack(pack: &ContextPack) -> String {
    let activation_json = pack
        .activation_summary
        .as_ref()
        .map(activation_summary)
        .unwrap_or_else(|| "null".to_string());
    let file_contents_json = pack
        .file_contents
        .iter()
        .map(file_content)
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"task\":{},\"summary\":{},\"signals\":{},\"overview\":{},\"anchors\":[{}],\"in_scope\":{},\"out_of_scope\":{},\"dependencies\":[{}],\"impact\":[{}],\"snippets\":[{}],\"file_contents\":[{}],\"risk_flags\":[{}],\"navigation_order\":{},\"budget\":{{\"max_anchors\":{},\"max_files\":{},\"max_snippets\":{},\"dependency_depth\":{},\"impact_depth\":{},\"snippet_window\":{},\"content_budget\":{},\"max_content_files\":{},\"max_lines_per_file\":{}}},\"confidence\":{{\"anchor_confidence\":{},\"scope_confidence\":{}}},\"activation_summary\":{}}}",
        task_input(&pack.task),
        pack_summary(&pack.summary),
        graph_signals(&pack.signals),
        repo_overview(pack),
        pack.anchors
            .iter()
            .map(anchor)
            .collect::<Vec<_>>()
            .join(","),
        scope_boundary(&pack.in_scope),
        scope_boundary(&pack.out_of_scope),
        pack.dependencies
            .iter()
            .map(dependency)
            .collect::<Vec<_>>()
            .join(","),
        pack.impact.iter().map(impact).collect::<Vec<_>>().join(","),
        pack.snippets
            .iter()
            .map(snippet)
            .collect::<Vec<_>>()
            .join(","),
        file_contents_json,
        pack.risk_flags
            .iter()
            .map(risk_flag)
            .collect::<Vec<_>>()
            .join(","),
        string_array(&pack.navigation_order),
        pack.budget.max_anchors,
        pack.budget.max_files,
        pack.budget.max_snippets,
        pack.budget.dependency_depth,
        pack.budget.impact_depth,
        pack.budget.snippet_window,
        pack.budget.content_budget,
        pack.budget.max_content_files,
        pack.budget.max_lines_per_file,
        pack.confidence.anchor_confidence,
        pack.confidence.scope_confidence,
        activation_json,
    )
}
