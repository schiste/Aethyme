//! Building the table from one reading of the store.

use super::{Route, current_serving_record, record_routes, route_alias, shared_route_groups};
use crate::environments::store::{EnvironmentStore, StoreError};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) fn route_table_snapshot(
    store: &EnvironmentStore,
    root: &Path,
    after_initial_list: &mut impl FnMut(),
    after_pointer_read: &mut impl FnMut(),
) -> Result<Option<Vec<Route>>, StoreError> {
    let initial_records = store.list(None)?;
    let initial_groups = shared_route_groups(&initial_records)?;
    after_initial_list();
    let mut snapshots = Vec::with_capacity(initial_groups.len());
    let mut deferred_errors = Vec::new();

    for group in initial_groups.values() {
        let default_owner = group.default_owner();
        let snapshot = super::super::shared::serving_pointer_snapshot(
            root,
            &group.repository,
            &group.shared_name,
            default_owner.as_deref().ok(),
        )
        .map_err(|error| {
            StoreError::Corrupt(format!(
                "could not read serving pointer for shared environment {:?}: {error}",
                group.shared_name
            ))
        })?;
        after_pointer_read();
        snapshots.push((group, snapshot));
    }

    // The pointer can be published after the initial database list sees the
    // old slot but before its atomic rename. Refresh the complete table after
    // capturing pointers and retry if any shared owner set changed; otherwise
    // the new pointer could select an owner absent from the canonical routes.
    let records = store.list(None)?;
    let groups = shared_route_groups(&records)?;
    if groups != initial_groups {
        return Ok(None);
    }
    let mut routes: Vec<Route> = records
        .iter()
        .filter(|record| record.phase.retains_worktree())
        .flat_map(|record| record_routes(record, root, None))
        .collect();

    for (group, snapshot) in &snapshots {
        let owner = match snapshot.owner() {
            Some(owner) if group.owners.contains(owner) => owner.to_string(),
            Some(owner) => {
                // A new owner may appear just after the refreshed list. Re-list
                // only on this exceptional path and rebuild if its owner set
                // moved; a stable unknown pointer remains a corruption error.
                let latest_groups = shared_route_groups(&store.list(None)?)?;
                if latest_groups != groups {
                    return Ok(None);
                }
                deferred_errors.push(StoreError::Corrupt(format!(
                    "serving pointer for shared environment {:?} contains unknown owner {owner:?}",
                    group.shared_name
                )));
                continue;
            }
            None => match group.default_owner() {
                Ok(owner) => owner.to_string(),
                Err(error) => {
                    deferred_errors.push(error);
                    continue;
                }
            },
        };

        // The pointer chooses the slot. Re-read its record and grant only
        // after capturing the pointer generation; the initial route-table
        // list may have observed that slot while it was still starting.
        match current_serving_record(store, &records, group, &owner, snapshot.exists()) {
            Ok(Some(record)) => {
                if let Some(alias) = route_alias(root, &record.env_id) {
                    let alias = alias.to_ascii_lowercase();
                    if let Some(route) = record_routes(&record, root, Some(&alias))
                        .into_iter()
                        .find(|route| route.host == alias)
                    {
                        routes.push(route);
                    } else if snapshot.exists() {
                        deferred_errors.push(StoreError::Corrupt(format!(
                            "serving slot for shared environment {:?} has no routed component for its alias",
                            group.shared_name
                        )));
                    }
                }
            }
            Ok(None) => {}
            Err(error) => deferred_errors.push(error),
        }
    }

    // A rename during any group's read invalidates the whole table. Check
    // after all groups so later work cannot leave an earlier group stale.
    for (group, snapshot) in &snapshots {
        let current = snapshot
            .is_current(root, &group.repository, &group.shared_name)
            .map_err(|error| {
                StoreError::Corrupt(format!(
                    "could not verify serving pointer for shared environment {:?}: {error}",
                    group.shared_name
                ))
            })?;
        if !current {
            return Ok(None);
        }
    }
    if let Some(error) = deferred_errors.into_iter().next() {
        return Err(error);
    }

    routes.sort_by(|a, b| a.host.cmp(&b.host));
    Ok(Some(routes))
}

/// A stable tag for the table's content, for `ETag` / `If-None-Match`.
pub fn etag(routes: &[Route]) -> String {
    let bytes = serde_json::to_vec(routes).unwrap_or_default();
    format!("\"{}\"", &format!("{:x}", Sha256::digest(bytes))[..16])
}
