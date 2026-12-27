//! Environments tied to a worktree or lease.

use super::Lifecycle;
use crate::environments::store::EnvironmentStore;
use crate::resources::HostResourceCoordinator;
use std::path::Path;

/// The id of the environment that owns `lease_id`, if any. Generic lease
/// release and reconcile refuse such leases.
pub fn environment_owning_lease(
    store_path: &Path,
    lease_id: &str,
) -> Result<Option<String>, super::super::store::StoreError> {
    let Some(store) = EnvironmentStore::open_read_only(store_path)? else {
        return Ok(None);
    };
    Ok(store
        .list(None)?
        .into_iter()
        .find(|r| {
            r.reservation_lease_id.as_deref() == Some(lease_id)
                || r.capacity_lease_id.as_deref() == Some(lease_id)
        })
        .map(|r| r.env_id))
}

/// Destroy every live environment of `worktree` before it is removed.
/// `Err` names what could not be destroyed; the caller must not remove the
/// worktree. A host with no environment store is a no-op.
pub fn destroy_for_worktree_with(
    store_path: &Path,
    host_db: &Path,
    root: &Path,
    worktree: &Path,
) -> Result<Vec<String>, String> {
    let fingerprint = crate::console::worktree_fingerprint(worktree);
    let Some(reader) =
        EnvironmentStore::open_read_only(store_path).map_err(|error| error.to_string())?
    else {
        return Ok(Vec::new());
    };
    let live: Vec<String> = reader
        .list(None)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|r| r.worktree_fingerprint == fingerprint && r.phase.retains_worktree())
        .map(|r| r.env_id)
        .collect();
    drop(reader);
    if live.is_empty() {
        return Ok(Vec::new());
    }
    let mut lifecycle = Lifecycle {
        store: EnvironmentStore::open(store_path).map_err(|e| e.to_string())?,
        coordinator: HostResourceCoordinator::open(host_db).map_err(|e| e.to_string())?,
        root: root.to_path_buf(),
        holder_pid: None,
        hook_timeout: super::super::exec::DEFAULT_HOOK_TIMEOUT,
        actor: "worktree-removal".into(),
    };
    let mut failed = Vec::new();
    for env_id in &live {
        if let Err(error) = lifecycle.down(env_id, None) {
            failed.push(format!("{env_id}: {error}"));
        }
    }
    if failed.is_empty() {
        Ok(live)
    } else {
        Err(format!(
            "environments of this worktree could not be destroyed, so it was kept: {}; fix the cause and run `aethyme env destroy <id> --retry`, or `aethyme env destroy <id> --abandon --reason \"...\"`",
            failed.join("; ")
        ))
    }
}

/// [`destroy_for_worktree_with`] on the default host paths.
pub fn destroy_for_worktree(worktree: &Path) -> Result<Vec<String>, String> {
    let store = super::super::store::default_store_path().map_err(|error| error.to_string())?;
    let host_db =
        crate::resources::default_host_resource_db_path().map_err(|error| error.to_string())?;
    let root = super::super::logs::environments_directory()
        .ok_or_else(|| "host state directory is unavailable".to_owned())?;
    destroy_for_worktree_with(&store, &host_db, &root, worktree)
}
