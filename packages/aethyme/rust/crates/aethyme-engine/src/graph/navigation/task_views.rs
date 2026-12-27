//! Symbols in the scope of a change.

use super::*;

pub fn task_anchors_view(map: &RepositoryMap, task: &TaskInput) -> TaskAnchorsView {
    let anchors = resolve_anchors(map, task, 5);
    TaskAnchorsView {
        task: task.raw.clone(),
        anchors,
    }
}

pub fn task_scope_view(map: &RepositoryMap, task: &TaskInput) -> TaskScopeView {
    let anchors = resolve_anchors(map, task, 5);
    // Memoized on RepositoryMap — first read computes, subsequent reads
    // are pointer-cheap. Saves repeating ~25 seconds of signals
    // evaluation across anchors + scope + next on a 12K-file repo.
    let signals = map.signals();
    let max_files = if task.kind.is_change_task() && signals.hidden_coupling.score < 35 {
        4
    } else if task.kind.is_change_task() {
        6
    } else {
        8
    };
    let mut in_scope = build_in_scope(map, &anchors, max_files);
    let out_of_scope = build_out_of_scope(map, &anchors, &task.kind);
    let risks = risks_for_anchors(map, &anchors);
    if task.kind.is_change_task() {
        extend_change_scope(map, &anchors, &mut in_scope);
        cap_change_scope(&mut in_scope, max_files);
    }

    TaskScopeView {
        task: task.raw.clone(),
        navigation_order: task_navigation_order(map, task, &anchors),
        in_scope_files: in_scope.files.into_iter().map(|item| item.value).collect(),
        in_scope_symbols: in_scope
            .symbols
            .into_iter()
            .map(|item| item.value)
            .collect(),
        in_scope_areas: in_scope.areas.into_iter().map(|item| item.value).collect(),
        out_of_scope: out_of_scope
            .areas
            .into_iter()
            .map(|item| item.value)
            .collect(),
        risks,
    }
}

pub fn task_next_view(map: &RepositoryMap, task: &TaskInput) -> GraphRelationView {
    let anchors = resolve_anchors(map, task, 5);
    let signals = map.signals();
    let items = if task.kind.is_explain_repo() {
        let overview = graph_overview_view(map);
        overview_navigation_order(&overview)
            .iter()
            .filter_map(|item| relation_item_for_display(map, item, "next"))
            .collect::<Vec<_>>()
    } else if task.kind.is_change_task() {
        let mut items = change_task_next_items(map, &anchors);
        if signals.hidden_coupling.score < 35 {
            items.truncate(2);
        }
        items
    } else {
        task_navigation_order(map, task, &anchors)
            .iter()
            .filter_map(|item| relation_item_for_display(map, item, "next"))
            .collect::<Vec<_>>()
    };
    GraphRelationView {
        target: task.raw.clone(),
        relation: "next".to_string(),
        items,
    }
}

pub fn task_expand_view(map: &RepositoryMap, target: &str) -> TaskExpandView {
    let dependencies = relation_strings(callees_view(map, target));
    let impact = relation_strings(callers_view(map, target));
    let docs = relation_strings(docs_view(map, target));
    let configs = relation_strings(configs_view(map, target));
    let risks = risks_for_target(map, target);
    TaskExpandView {
        node: target.to_string(),
        dependencies,
        impact,
        docs,
        configs,
        risks,
    }
}
