//! Blast radius and activation.

use super::*;

pub fn repo_overview_view(view: &RepoOverviewView) -> String {
    format!(
        "{{\"repo\":{},\"signals\":{},\"overview_docs\":{},\"code_areas\":{},\"reference_areas\":{},\"subareas\":{},\"entrypoints\":{},\"key_configs\":{},\"representative_code_files\":{},\"representative_docs\":{}}}",
        string(&view.repo),
        graph_signals(&view.signals),
        string_array(&view.overview_docs),
        string_array(&view.code_areas),
        string_array(&view.reference_areas),
        string_array(&view.subareas),
        string_array(&view.entrypoints),
        string_array(&view.key_configs),
        string_array(&view.representative_code_files),
        string_array(&view.representative_docs),
    )
}
