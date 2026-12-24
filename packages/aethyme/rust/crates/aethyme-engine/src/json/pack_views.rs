//! Blast radius and activation.

use super::*;

fn pack_snapshot(snapshot: &PackSnapshot) -> String {
    let readme_path = snapshot
        .readme_path
        .as_deref()
        .map(string)
        .unwrap_or_else(|| "null".to_string());
    format!(
        "{{\"languages\":{},\"top_level_dirs\":{},\"readme_path\":{}}}",
        string_array(&snapshot.languages),
        string_array(&snapshot.top_level_dirs),
        readme_path,
    )
}

pub(super) fn pack_summary(summary: &PackSummary) -> String {
    format!(
        "{{\"snapshot\":{},\"files_count\":{},\"functions_count\":{},\"classes_count\":{},\"docs_count\":{},\"configs_count\":{}}}",
        pack_snapshot(&summary.snapshot),
        summary.files_count,
        summary.functions_count,
        summary.classes_count,
        summary.docs_count,
        summary.configs_count,
    )
}

pub(super) fn repo_overview(pack: &ContextPack) -> String {
    format!(
        "{{\"overview_docs\":{},\"code_areas\":{},\"reference_areas\":{},\"subareas\":{},\"entrypoints\":{},\"key_configs\":{},\"representative_code_files\":{},\"representative_docs\":{}}}",
        string_array(&pack.overview.overview_docs),
        string_array(&pack.overview.code_areas),
        string_array(&pack.overview.reference_areas),
        string_array(&pack.overview.subareas),
        string_array(&pack.overview.entrypoints),
        string_array(&pack.overview.key_configs),
        string_array(&pack.overview.representative_code_files),
        string_array(&pack.overview.representative_docs),
    )
}
