//! Symbols in the scope of a change.

use super::*;

pub fn task_anchors_view_redb(
    store: &ReadOnlyGraphStore,
    task: &TaskInput,
) -> Result<TaskAnchorsView, GraphStoreError> {
    let anchors = resolve_anchors_redb(store, task, 5)?;
    Ok(TaskAnchorsView {
        task: task.raw.clone(),
        anchors,
    })
}

pub fn task_scope_view_redb(
    store: &ReadOnlyGraphStore,
    task: &TaskInput,
) -> Result<TaskScopeView, GraphStoreError> {
    task_scope_with_anchors_redb(store, task).map(|(view, _)| view)
}

pub fn task_next_view_redb(
    store: &ReadOnlyGraphStore,
    task: &TaskInput,
) -> Result<GraphRelationView, GraphStoreError> {
    let anchors = resolve_anchors_redb(store, task, 5)?;
    let items = if task.kind.is_explain_repo() {
        overview_navigation_items_redb(store)?
    } else if task.kind.is_change_task() {
        change_task_next_items_redb(store, &anchors)?
    } else {
        let mut items = Vec::new();
        for item in task_navigation_order_redb(store, task, &anchors)? {
            if let Some(item) = relation_item_for_task_display_redb(store, &item, "next")? {
                items.push(item);
            }
        }
        items
    };
    Ok(GraphRelationView {
        target: task.raw.clone(),
        relation: "next".to_string(),
        items,
    })
}

pub fn task_expand_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<TaskExpandView, GraphStoreError> {
    let dependencies = relation_strings(callees_view_redb(store, target)?);
    let impact = relation_strings(callers_view_redb(store, target)?);
    let docs = relation_strings(docs_view_redb(store, target)?);
    let configs = relation_strings(configs_view_redb(store, target)?);
    let risks = risks_for_redb_target(store, target)?;
    Ok(TaskExpandView {
        node: target.to_string(),
        dependencies,
        impact,
        docs,
        configs,
        risks,
    })
}
