//! The marker that says which repository owns a worktree root.

use super::*;

impl Broker {
    pub(super) fn worktree_root_marker_exists_or_empty(
        &self,
        root: &Path,
    ) -> Result<bool, BrokerOpError> {
        let marker_path = root.join(WORKTREE_ROOT_MARKER);
        match std::fs::symlink_metadata(&marker_path) {
            Ok(_) => {
                self.verify_worktree_root_marker(
                    &marker_path,
                    &WorktreeRootMarker {
                        schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
                        repository_key: self.repository_worktree_key()?,
                        repository_root: self.main_root.clone(),
                    },
                )?;
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let first = std::fs::read_dir(root)
                    .and_then(|mut entries| entries.next().transpose())
                    .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
                        path: root.to_path_buf(),
                        reason: format!("cannot inspect unmarked worktree root: {error}"),
                    })?;
                if first.is_some() {
                    return Err(BrokerOpError::WorktreeRootUnavailable {
                        path: root.to_path_buf(),
                        reason: "nonempty unmarked directory cannot become a broker-owned root"
                            .into(),
                    });
                }
                Ok(false)
            }
            Err(error) => Err(BrokerOpError::WorktreeRootUnavailable {
                path: marker_path,
                reason: format!("cannot inspect ownership marker: {error}"),
            }),
        }
    }

    pub(in super::super) fn write_or_verify_worktree_root_marker(
        &self,
        root: &Path,
    ) -> Result<(), BrokerOpError> {
        // Recheck after permission setup. An existing witness is never replaced.
        if self.worktree_root_marker_exists_or_empty(root)? {
            return Ok(());
        }
        let marker_path = root.join(WORKTREE_ROOT_MARKER);
        let expected = WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: self.repository_worktree_key()?,
            repository_root: self.main_root.clone(),
        };
        let mut bytes = serde_json::to_vec_pretty(&expected).map_err(|error| {
            BrokerOpError::WorktreeRootUnavailable {
                path: marker_path.clone(),
                reason: error.to_string(),
            }
        })?;
        bytes.push(b'\n');
        if bytes.len() > crate::worktree_registry::MAX_RECORD_BYTES {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: marker_path,
                reason: "ownership marker exceeds its byte limit".into(),
            });
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = match options.open(&marker_path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return self.verify_worktree_root_marker(&marker_path, &expected);
            }
            Err(error) => {
                return Err(BrokerOpError::WorktreeRootUnavailable {
                    path: marker_path,
                    reason: error.to_string(),
                });
            }
        };
        crate::host_state::protect_host_state_path(&marker_path, false).map_err(|error| {
            BrokerOpError::WorktreeRootUnavailable {
                path: marker_path.clone(),
                reason: format!("cannot apply private marker permissions: {error}"),
            }
        })?;
        // A crash can leave an invalid, bounded marker. Future admission refuses
        // it; it must not be repaired by silently adopting directory contents.
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
                path: marker_path.clone(),
                reason: error.to_string(),
            })?;
        self.verify_worktree_root_marker(&marker_path, &expected)
    }

    pub(in super::super) fn verify_worktree_root_marker(
        &self,
        marker_path: &Path,
        expected: &WorktreeRootMarker,
    ) -> Result<(), BrokerOpError> {
        let root = marker_path
            .parent()
            .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                path: marker_path.to_path_buf(),
                reason: "ownership marker has no root directory".into(),
            })?;
        let actual = crate::worktree_registry::read_marker(root).map_err(|error| {
            BrokerOpError::WorktreeRootUnavailable {
                path: marker_path.to_path_buf(),
                reason: format!("invalid ownership marker: {error}"),
            }
        })?;
        if &actual != expected {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: marker_path.to_path_buf(),
                reason: "ownership marker belongs to a different repository checkout".into(),
            });
        }
        Ok(())
    }
}
