//! Host-wide cache inventory and eviction.

use super::{budget_bytes, cache_gc_deadline, gc_inventory};
use crate::environments::lifecycle::Lifecycle;
use crate::environments::store::EnvironmentStore;
use std::path::Path;
use std::time::Instant;

/// [`gc_inventory`] for the host's own cache, reading the environment store
/// without creating or migrating it.
pub fn host_gc_inventory(
    repository: &str,
    deadline: Option<Instant>,
) -> (
    Option<crate::GcEnvironmentCacheInventory>,
    Vec<crate::GcEnvironmentCacheCandidate>,
) {
    host_gc_inventory_in(
        crate::host_state::default_host_state_dir().as_deref(),
        repository,
        deadline,
    )
}

pub(crate) fn host_gc_inventory_in(
    host_state: Option<&Path>,
    repository: &str,
    deadline: Option<Instant>,
) -> (
    Option<crate::GcEnvironmentCacheInventory>,
    Vec<crate::GcEnvironmentCacheCandidate>,
) {
    let Some(host_state) = host_state else {
        return (None, Vec::new());
    };
    let deadline = cache_gc_deadline(deadline);
    let root = host_state.join(super::super::logs::ENVIRONMENTS_DIRECTORY);
    match EnvironmentStore::open_cache_gc_read_only_in(host_state, deadline) {
        Ok(store) => gc_inventory(Some(&store), &root, repository, budget_bytes(), deadline),
        Err(error) => {
            let (inventory, _) = gc_inventory(None, &root, repository, budget_bytes(), deadline);
            let refusal_code = if matches!(&error, super::super::store::StoreError::CacheGcDeadline)
            {
                "deadline_exceeded"
            } else {
                "store_unreadable"
            };
            let inventory = inventory.map(|inventory| crate::GcEnvironmentCacheInventory {
                complete: false,
                refusal_code: Some(refusal_code.into()),
                host_total_bytes: None,
                build_entries: None,
                build_bytes: None,
                in_use_entries: None,
                in_use_bytes: None,
                reclaimable_bytes: None,
                template_entries: None,
                refused: Some(format!("cannot read the environment store: {error}")),
                ..inventory
            });
            (inventory, Vec::new())
        }
    }
}

/// [`Lifecycle::evict_planned_build`] against the host's own cache.
pub fn host_gc_evict(
    candidate: &crate::GcEnvironmentCacheCandidate,
    deadline: Option<Instant>,
    before_delete: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let host_state = crate::host_state::default_host_state_dir();
    let resource_db = crate::resources::default_host_resource_db_path().ok();
    host_gc_evict_in(
        host_state.as_deref(),
        resource_db.as_deref(),
        candidate,
        deadline,
        before_delete,
    )
}

pub(crate) fn host_gc_evict_in(
    host_state: Option<&Path>,
    resource_db: Option<&Path>,
    candidate: &crate::GcEnvironmentCacheCandidate,
    deadline: Option<Instant>,
    before_delete: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let deadline = cache_gc_deadline(deadline);
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err("environment cache eviction exceeded its bounded deadline".into());
    }
    let host_state = host_state.ok_or("the host state directory is unavailable")?;
    let resource_db = resource_db.ok_or("the host resource database is unavailable")?;
    let root = host_state.join(super::super::logs::ENVIRONMENTS_DIRECTORY);
    let store = EnvironmentStore::open_cache_gc_read_only_in(host_state, deadline)
        .map_err(|e| e.to_string())?;
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err("environment cache eviction exceeded its bounded deadline".into());
    }
    let coordinator =
        crate::resources::HostResourceCoordinator::open(resource_db).map_err(|e| e.to_string())?;
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err("environment cache eviction exceeded its bounded deadline".into());
    }
    let mut lifecycle = Lifecycle {
        store,
        coordinator,
        root,
        holder_pid: None,
        hook_timeout: super::super::exec::DEFAULT_HOOK_TIMEOUT,
        actor: "broker gc apply".into(),
    };
    lifecycle.evict_planned_build_with(candidate, deadline, before_delete)
}
