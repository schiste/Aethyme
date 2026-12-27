//! Publishing the marker and registration of a fresh root.

use super::*;

impl Broker {
    pub(super) fn finish_fresh_worktree_root(
        &mut self,
        reservation: &crate::store::repository_binding::FreshRepositoryRootReservation,
        expected_parent: &BoundDirectoryIdentity,
        admission: crate::worktree_registry::RegistrationAdmission,
    ) -> Result<String, BrokerOpError> {
        self.finish_fresh_worktree_root_with_optional_admission_and_checkpoint_and_sync(
            reservation,
            expected_parent,
            Some(admission),
            |_, _| Ok(()),
            sync_bound_directory,
        )
    }

    #[cfg(all(test, unix))]
    pub(super) fn finish_fresh_worktree_root_with_checkpoint(
        &mut self,
        reservation: &crate::store::repository_binding::FreshRepositoryRootReservation,
        expected_parent: &BoundDirectoryIdentity,
        checkpoint: impl FnMut(FreshRootPublicationCheckpoint, &Path) -> Result<(), String>,
    ) -> Result<String, BrokerOpError> {
        self.finish_fresh_worktree_root_with_checkpoint_and_sync(
            reservation,
            expected_parent,
            checkpoint,
            sync_bound_directory,
        )
    }

    #[cfg(all(test, unix))]
    pub(super) fn finish_fresh_worktree_root_with_checkpoint_and_sync(
        &mut self,
        reservation: &crate::store::repository_binding::FreshRepositoryRootReservation,
        expected_parent: &BoundDirectoryIdentity,
        checkpoint: impl FnMut(FreshRootPublicationCheckpoint, &Path) -> Result<(), String>,
        sync_directory: impl FnMut(&Path, &BoundDirectoryIdentity) -> Result<(), String>,
    ) -> Result<String, BrokerOpError> {
        self.finish_fresh_worktree_root_with_optional_admission_and_checkpoint_and_sync(
            reservation,
            expected_parent,
            None,
            checkpoint,
            sync_directory,
        )
    }

    fn finish_fresh_worktree_root_with_optional_admission_and_checkpoint_and_sync(
        &mut self,
        reservation: &crate::store::repository_binding::FreshRepositoryRootReservation,
        expected_parent: &BoundDirectoryIdentity,
        admission: Option<crate::worktree_registry::RegistrationAdmission>,
        mut checkpoint: impl FnMut(FreshRootPublicationCheckpoint, &Path) -> Result<(), String>,
        mut sync_directory: impl FnMut(&Path, &BoundDirectoryIdentity) -> Result<(), String>,
    ) -> Result<String, BrokerOpError> {
        let root = &reservation.worktree_root;
        let parent = root
            .parent()
            .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: "reserved root has no parent".into(),
            })?;
        if bound_directory_identity(parent).as_ref() != Ok(expected_parent) {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: "root parent identity changed after reservation".into(),
            });
        }
        let admission = match admission {
            Some(admission) => admission,
            None => self.admit_fresh_worktree_root_registration(root)?,
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = std::fs::DirBuilder::new();
            builder.mode(0o700);
            builder
                .create(root)
                .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
                    path: root.clone(),
                    reason: format!("cannot create reserved root without replacement: {error}"),
                })?;
        }
        #[cfg(not(unix))]
        {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: "fresh root creation requires Unix no-follow identity checks".into(),
            });
        }
        let identity = bound_directory_identity(root).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!("cannot capture created worktree-root identity: {reason}"),
            }
        })?;
        if !matches!(root.canonicalize(), Ok(actual) if actual == *root) {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: "created root did not retain its reserved canonical path".into(),
            });
        }
        self.worktree_root_marker_exists_or_empty(root)?;
        crate::host_state::protect_host_state_path(root, true).map_err(|error| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!("cannot apply private directory permissions: {error}"),
            }
        })?;
        verify_private_worktree_root_permissions(root).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!("cannot verify private worktree-root permissions: {reason}"),
            }
        })?;
        require_bound_directory_identity(root, &identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!(
                    "created worktree-root identity changed during protection: {reason}"
                ),
            }
        })?;
        sync_directory(parent, expected_parent).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: format!("cannot durably publish reserved worktree-root name: {reason}"),
            }
        })?;
        require_bound_directory_identity(root, &identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!(
                    "created worktree-root identity changed during admission: {reason}"
                ),
            }
        })?;
        self.write_or_verify_worktree_root_marker(root)?;
        require_bound_directory_identity(root, &identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!(
                    "created worktree-root identity changed after marker publication: {reason}"
                ),
            }
        })?;
        sync_directory(root, &identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!("cannot durably sync worktree-root marker namespace: {reason}"),
            }
        })?;
        checkpoint(
            FreshRootPublicationCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord,
            root,
        )
        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: root.clone(),
            reason: format!("fresh-root publication stopped before registry record: {reason}"),
        })?;
        require_bound_directory_identity(root, &identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!(
                    "created worktree-root identity changed before registry record: {reason}"
                ),
            }
        })?;
        let marker = WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: reservation.identity.repository_key.clone(),
            repository_root: reservation.identity.repository_root.clone(),
        };
        admission
            .record(root, &marker, reservation.source)
            .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!("cannot retain worktree storage discovery: {error}"),
            })?;
        require_bound_directory_identity(root, &identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!(
                    "created worktree-root identity changed after registry record: {reason}"
                ),
            }
        })?;
        checkpoint(
            FreshRootPublicationCheckpoint::RegistryRowDurablyRecorded,
            root,
        )
        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: root.clone(),
            reason: format!("fresh-root publication stopped after registry record: {reason}"),
        })?;
        require_bound_directory_identity(root, &identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!(
                    "created worktree-root identity changed after registry record checkpoint: {reason}"
                ),
            }
        })?;
        require_bound_directory_identity(parent, expected_parent).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: format!(
                    "worktree-root parent changed after registry record checkpoint: {reason}"
                ),
            }
        })?;
        crate::warn_unrecorded(
            "write worktree build defaults",
            write_worktree_build_defaults(root),
        );
        require_bound_directory_identity(root, &identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!(
                    "created worktree-root identity changed after build defaults: {reason}"
                ),
            }
        })?;
        sync_directory(root, &identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: root.clone(),
                reason: format!("cannot durably sync created worktree-root entries: {reason}"),
            }
        })?;
        sync_directory(parent, expected_parent).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: format!("cannot durably sync reserved worktree-root parent: {reason}"),
            }
        })?;
        serde_json::to_string(&identity).map_err(|error| BrokerOpError::WorktreeRootUnavailable {
            path: root.clone(),
            reason: format!("cannot persist created worktree-root identity: {error}"),
        })
    }
}
