//! The host policy and the marker of a root.

use super::*;

pub(super) fn host_policy(main_root: &Path) -> (crate::RetentionPolicy, Vec<String>) {
    match crate::load_retention_policy(main_root) {
        Ok(policy) => (policy, Vec::new()),
        Err(error) => (
            crate::RetentionPolicy::default(),
            vec![format!(
                "could not load the invoking repository's retention policy; using the default {} day orphan grace period: {error}",
                crate::RetentionPolicy::default().orphan_worktree_roots_days
            )],
        ),
    }
}

pub(super) fn read_marker(root: &Path) -> MarkerObservation {
    let path = root.join(WORKTREE_ROOT_MARKER);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return MarkerObservation {
                status: StorageMarkerStatus::Missing,
                marker: None,
                bytes: None,
                error: Some(format!("{} is missing", path.display())),
            };
        }
        Err(error) => {
            return MarkerObservation {
                status: StorageMarkerStatus::Invalid,
                marker: None,
                bytes: None,
                error: Some(format!("cannot inspect {}: {error}", path.display())),
            };
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return MarkerObservation {
            status: StorageMarkerStatus::Invalid,
            marker: None,
            bytes: None,
            error: Some(format!("{} is not a regular file", path.display())),
        };
    }
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return MarkerObservation {
                status: StorageMarkerStatus::Invalid,
                marker: None,
                bytes: None,
                error: Some(format!("cannot read {}: {error}", path.display())),
            };
        }
    };
    let marker = match serde_json::from_slice::<WorktreeRootMarker>(&bytes) {
        Ok(marker)
            if marker.schema_version == WORKTREE_ROOT_SCHEMA_VERSION
                && !marker.repository_key.is_empty()
                && marker.repository_root.is_absolute() =>
        {
            marker
        }
        Ok(marker) => {
            return MarkerObservation {
                status: StorageMarkerStatus::Invalid,
                marker: None,
                bytes: Some(bytes),
                error: Some(format!(
                    "{} has invalid ownership-marker fields (schema {}, key {:?}, repository root {})",
                    path.display(),
                    marker.schema_version,
                    marker.repository_key,
                    marker.repository_root.display()
                )),
            };
        }
        Err(error) => {
            return MarkerObservation {
                status: StorageMarkerStatus::Invalid,
                marker: None,
                bytes: Some(bytes),
                error: Some(format!("{} is unreadable: {error}", path.display())),
            };
        }
    };
    MarkerObservation {
        status: StorageMarkerStatus::Valid,
        marker: Some(marker),
        bytes: Some(bytes),
        error: None,
    }
}
