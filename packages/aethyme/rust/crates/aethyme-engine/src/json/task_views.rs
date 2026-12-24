//! Blast radius and activation.

use super::*;

pub fn task_anchors_view(view: &TaskAnchorsView) -> String {
    format!(
        "{{\"task\":{},\"anchors\":[{}]}}",
        string(&view.task),
        view.anchors
            .iter()
            .map(anchor)
            .collect::<Vec<_>>()
            .join(",")
    )
}

pub fn task_scope_view(view: &TaskScopeView) -> String {
    format!(
        "{{\"task\":{},\"navigation_order\":{},\"in_scope_files\":{},\"in_scope_symbols\":{},\"in_scope_areas\":{},\"out_of_scope\":{},\"risks\":{}}}",
        string(&view.task),
        string_array(&view.navigation_order),
        string_array(&view.in_scope_files),
        string_array(&view.in_scope_symbols),
        string_array(&view.in_scope_areas),
        string_array(&view.out_of_scope),
        string_array(&view.risks),
    )
}

pub fn task_localization_view(
    anchors: &TaskAnchorsView,
    scope: &TaskScopeView,
    next: &GraphRelationView,
) -> String {
    format!(
        "{{\"task\":{},\"anchors\":{},\"scope\":{},\"next\":{}}}",
        string(&anchors.task),
        task_anchors_view(anchors),
        task_scope_view(scope),
        graph_relation(next),
    )
}

pub fn task_expand_view(view: &TaskExpandView) -> String {
    format!(
        "{{\"node\":{},\"dependencies\":{},\"impact\":{},\"docs\":{},\"configs\":{},\"risks\":{}}}",
        string(&view.node),
        string_array(&view.dependencies),
        string_array(&view.impact),
        string_array(&view.docs),
        string_array(&view.configs),
        string_array(&view.risks),
    )
}
