//! A consistent snapshot of the route table.

use super::{Route, SERVING_SNAPSHOT_ATTEMPTS, route_table_snapshot};
use crate::environments::store::{EnvironmentStore, StoreError};
use std::path::Path;

pub fn route_table(store: &EnvironmentStore, root: &Path) -> Result<Vec<Route>, StoreError> {
    route_table_with_observer(store, root, || {}, || {})
}

#[cfg(test)]
pub(in crate::environments) fn route_table_with_test_hook(
    store: &EnvironmentStore,
    root: &Path,
    hook: impl FnMut(),
) -> Result<Vec<Route>, StoreError> {
    route_table_with_observer(store, root, || {}, hook)
}

#[cfg(test)]
pub(in crate::environments) fn route_table_with_list_hook(
    store: &EnvironmentStore,
    root: &Path,
    hook: impl FnMut(),
) -> Result<Vec<Route>, StoreError> {
    route_table_with_observer(store, root, hook, || {})
}

pub(super) fn route_table_with_observer(
    store: &EnvironmentStore,
    root: &Path,
    mut after_initial_list: impl FnMut(),
    mut after_pointer_read: impl FnMut(),
) -> Result<Vec<Route>, StoreError> {
    for _ in 0..SERVING_SNAPSHOT_ATTEMPTS {
        if let Some(routes) = route_table_snapshot(
            store,
            root,
            &mut after_initial_list,
            &mut after_pointer_read,
        )? {
            return Ok(routes);
        }
    }
    Err(StoreError::Corrupt(format!(
        "shared serving selection changed during {SERVING_SNAPSHOT_ATTEMPTS} route snapshots; retry after the redeploy settles"
    )))
}
