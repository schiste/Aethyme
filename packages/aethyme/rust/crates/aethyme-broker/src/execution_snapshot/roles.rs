//! Inspecting materialization roles and paths.

use super::*;

pub(super) fn inspect_roles(
    store: &CollaborationStore,
    spec: &ExecutionSpec,
    limit: u64,
) -> Result<MaterializationPlan, SnapshotError> {
    let raw = spec
        .preparation
        .as_ref()
        .map(|p| p.materialized_source.as_str())
        .unwrap_or(&spec.candidate_source);
    let mut total = 0;
    let mut roles = Vec::new();
    for (role, id) in [
        ("source", Some(raw)),
        ("harness", Some(spec.harness.as_str())),
        ("dependencies", spec.dependencies.as_deref()),
        ("configuration", spec.configuration.as_deref()),
        ("dataset", spec.dataset.as_deref()),
    ] {
        if let Some(id) = id {
            let id = source(id)?;
            let manifest = inspect(store, &id, &mut total)?;
            if total > limit {
                return Err(SnapshotError::Limit);
            }
            roles.push(MaterializationRole {
                name: role,
                id,
                manifest,
            });
        }
    }
    let manifests: Vec<_> = roles
        .iter()
        .map(|role| (role.name, &role.manifest))
        .collect();
    validate_materialization_bounds(&manifests)?;
    Ok(MaterializationPlan { roles })
}

fn validate_materialization_paths(snapshot: &SourceSnapshot) -> Result<(), SnapshotError> {
    for entry in snapshot.entries() {
        let path = std::str::from_utf8(entry.path())
            .map_err(|_| SnapshotError::Unsupported("non-UTF-8 path".into()))?;
        let components: Vec<_> = path.split('/').collect();
        if components.len() > MAX_MATERIALIZED_PATH_DEPTH {
            return Err(SnapshotError::MaterializationLimit(
                "path depth exceeds 64 components",
            ));
        }
        if components
            .iter()
            .any(|component| component.len() > MAX_MATERIALIZED_COMPONENT_BYTES)
        {
            return Err(SnapshotError::MaterializationLimit(
                "path component exceeds 255 bytes",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_materialization_bounds(
    roles: &[(&str, &SourceSnapshot)],
) -> Result<(), SnapshotError> {
    let mut file_count = 0usize;
    // Count each role root. Materialized file paths add their implicit parent
    // directories; the temporary workspace container itself is not a role node.
    let mut node_count = roles.len();

    for (_, manifest) in roles {
        validate_materialization_paths(manifest)?;
        // SourceSnapshot entries are in raw-path order. Shared parent
        // directories are therefore the common component prefix with the
        // preceding file in this role; counting only the suffix avoids an
        // unbounded temporary set of every path prefix.
        let mut previous_components: Vec<&str> = Vec::new();
        for entry in manifest.entries() {
            file_count = file_count.checked_add(1).ok_or(SnapshotError::Limit)?;
            if file_count > MAX_MATERIALIZED_FILES {
                return Err(SnapshotError::MaterializationLimit(
                    "aggregate file count exceeds 8192",
                ));
            }

            let path = std::str::from_utf8(entry.path())
                .map_err(|_| SnapshotError::Unsupported("non-UTF-8 path".into()))?;
            let components: Vec<_> = path.split('/').collect();

            let current_directories = &components[..components.len().saturating_sub(1)];
            let shared_directories = previous_components
                .iter()
                .zip(current_directories)
                .take_while(|(previous, current)| previous == current)
                .count();
            node_count = node_count
                .checked_add(current_directories.len().saturating_sub(shared_directories))
                .ok_or(SnapshotError::Limit)?;
            if node_count > MAX_MATERIALIZED_NODES {
                return Err(SnapshotError::MaterializationLimit(
                    "aggregate file and directory node count exceeds 16384",
                ));
            }

            node_count = node_count.checked_add(1).ok_or(SnapshotError::Limit)?;
            if node_count > MAX_MATERIALIZED_NODES {
                return Err(SnapshotError::MaterializationLimit(
                    "aggregate file and directory node count exceeds 16384",
                ));
            }
            previous_components = components;
        }
    }
    Ok(())
}
