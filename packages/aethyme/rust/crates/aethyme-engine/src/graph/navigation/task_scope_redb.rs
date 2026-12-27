//! Symbols in the scope of a change.

use super::*;

/// Return the same resolved anchors used by the scope query for consumers
/// that also need precise source locations.
pub fn task_scope_with_anchors_redb(
    store: &ReadOnlyGraphStore,
    task: &TaskInput,
) -> Result<(TaskScopeView, Vec<Anchor>), GraphStoreError> {
    let anchors = resolve_anchors_redb(store, task, 5)?;
    let max_files = if task.kind.is_change_task() { 6 } else { 8 };
    let mut in_scope = build_in_scope_redb(store, &anchors, max_files)?;
    let out_of_scope = build_out_of_scope_redb(store, &anchors, &task.kind)?;
    let risks = risks_for_redb_anchors(store, &anchors)?;
    if task.kind.is_change_task() {
        extend_change_scope_redb(store, &anchors, &mut in_scope)?;
        cap_change_scope(&mut in_scope, max_files);
    }

    let view = TaskScopeView {
        task: task.raw.clone(),
        navigation_order: task_navigation_order_redb(store, task, &anchors)?,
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
    };
    Ok((view, anchors))
}
