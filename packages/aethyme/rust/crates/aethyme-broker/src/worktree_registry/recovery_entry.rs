//! Planning and beginning a fresh registry recovery.

use super::*;

pub(crate) fn plan_fresh_root_registry_recovery(
    host_operation_database: &Path,
    root: &Path,
    expected_marker: &WorktreeRootMarker,
    expected_source: WorktreeRootSource,
) -> io::Result<FreshRootRegistryObservation> {
    let guard = begin_fresh_root_registry_recovery(
        host_operation_database,
        root,
        expected_marker,
        expected_source,
    )?;
    Ok(guard.observation.clone())
}

pub(crate) fn begin_fresh_root_registry_recovery(
    host_operation_database: &Path,
    root: &Path,
    expected_marker: &WorktreeRootMarker,
    expected_source: WorktreeRootSource,
) -> io::Result<FreshRootRegistryRecoveryGuard> {
    registry_outside_root(host_operation_database, root)?;
    let lock_path = registry_path(host_operation_database)?.with_extension("lock");
    let exclusion = match fs::symlink_metadata(&lock_path) {
        Ok(_) => Some(registry_lock(host_operation_database, false)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let observation = observe_fresh_root_registry_locked(
        host_operation_database,
        root,
        expected_marker,
        expected_source,
    )?;
    Ok(FreshRootRegistryRecoveryGuard {
        host_operation_database: host_operation_database.to_path_buf(),
        root: root.to_path_buf(),
        expected_marker: expected_marker.clone(),
        expected_source,
        exclusion,
        observation,
    })
}
