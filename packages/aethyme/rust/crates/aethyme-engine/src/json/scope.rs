//! Blast radius and activation.

use super::*;

fn scope_item(item: &ScopeItem) -> String {
    format!(
        "{{\"value\":{},\"kind\":{},\"reason\":{}}}",
        string(&item.value),
        string(scope_kind(&item.kind)),
        string(&item.reason)
    )
}

pub(super) fn scope_boundary(boundary: &ScopeBoundary) -> String {
    format!(
        "{{\"files\":[{}],\"symbols\":[{}],\"areas\":[{}]}}",
        boundary
            .files
            .iter()
            .map(scope_item)
            .collect::<Vec<_>>()
            .join(","),
        boundary
            .symbols
            .iter()
            .map(scope_item)
            .collect::<Vec<_>>()
            .join(","),
        boundary
            .areas
            .iter()
            .map(scope_item)
            .collect::<Vec<_>>()
            .join(",")
    )
}

pub(super) fn task_input(task: &TaskInput) -> String {
    format!(
        "{{\"raw\":{},\"normalized\":{},\"kind\":{}}}",
        string(&task.raw),
        string(&task.normalized),
        string(task_kind(&task.kind))
    )
}
