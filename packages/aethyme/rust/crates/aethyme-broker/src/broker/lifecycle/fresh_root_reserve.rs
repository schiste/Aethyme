//! Reserving and creating a fresh worktree root.

use super::*;

impl Broker {
    pub(super) fn reserve_and_create_fresh_worktree_root(
        &mut self,
        candidate: FreshWorktreeRootCandidate,
        fallback_reason: Option<String>,
        bootstrap_lock: Option<std::fs::File>,
    ) -> Result<WorktreePlacement, BrokerOpError> {
        use crate::store::repository_binding::{
            FreshRepositoryRootReservation, RepositoryWorktreeBindingOrigin,
            RepositoryWorktreeBindingState,
        };

        let binding = self.store.repository_worktree_binding()?;
        let identity =
            fresh_root_identity(&binding, &self.main_root, &self.repo, self.store.db_path())?;
        let reservation_digest = fresh_root_reservation_digest(
            &identity,
            &candidate.root,
            candidate.layout,
            candidate.source,
            &candidate.parent_identity_json,
        )?;
        let reservation = FreshRepositoryRootReservation {
            identity: identity.clone(),
            worktree_root: candidate.root.clone(),
            layout: candidate.layout,
            source: candidate.source,
            reservation_digest: reservation_digest.clone(),
            parent_identity_json: candidate.parent_identity_json.clone(),
        };
        let _bootstrap_lock = match bootstrap_lock {
            Some(lock) => lock,
            None => crate::store::fresh_database::acquire_repository_binding_lock(
                &self.main_root,
                self.store.db_path(),
            )?,
        };
        let current = self.store.repository_worktree_binding()?;
        if current.state != RepositoryWorktreeBindingState::FreshUnbound
            || current.origin != Some(RepositoryWorktreeBindingOrigin::Fresh)
            || current.repository_root.as_deref() != Some(identity.repository_root.as_path())
            || current.git_common_dir.as_deref() != Some(identity.git_common_dir.as_path())
            || current.repository_key.as_deref() != Some(identity.repository_key.as_str())
            || current.broker_db_path.as_deref() != Some(identity.broker_db_path.as_path())
            || current.bootstrap_nonce.as_deref() != Some(identity.bootstrap_nonce.as_str())
        {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: candidate.root,
                reason: "fresh database binding changed before root reservation".into(),
            });
        }
        let parent =
            candidate
                .root
                .parent()
                .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                    path: candidate.root.clone(),
                    reason: "reserved root has no parent".into(),
                })?;
        let expected_parent: BoundDirectoryIdentity =
            serde_json::from_str(&candidate.parent_identity_json).map_err(|error| {
                BrokerOpError::WorktreeRootUnavailable {
                    path: parent.to_path_buf(),
                    reason: format!("reserved parent identity is invalid: {error}"),
                }
            })?;
        let actual_parent = bound_directory_identity(parent).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: format!("root parent changed before reservation: {reason}"),
            }
        })?;
        if actual_parent != expected_parent {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: "root parent identity changed before reservation".into(),
            });
        }
        let registration_admission =
            self.admit_fresh_worktree_root_registration(&candidate.root)?;
        self.store
            .reserve_fresh_repository_worktree_root(&reservation)?;

        let result =
            self.finish_fresh_worktree_root(&reservation, &expected_parent, registration_admission);
        match result {
            Ok(root_identity_json) => {
                let completion = verify_private_worktree_root_permissions(
                    &reservation.worktree_root,
                )
                .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                    path: reservation.worktree_root.clone(),
                    reason: format!(
                        "cannot verify private worktree-root permissions before binding: {reason}"
                    ),
                })
                .and_then(|()| {
                    let expected_root: BoundDirectoryIdentity =
                        serde_json::from_str(&root_identity_json).map_err(|error| {
                            BrokerOpError::WorktreeRootUnavailable {
                                path: reservation.worktree_root.clone(),
                                reason: format!(
                                    "created worktree-root identity is invalid: {error}"
                                ),
                            }
                        })?;
                    require_bound_directory_identity(&reservation.worktree_root, &expected_root)
                        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                            path: reservation.worktree_root.clone(),
                            reason: format!(
                                "created worktree-root identity changed before binding: {reason}"
                            ),
                        })?;
                    require_bound_directory_identity(
                        reservation.worktree_root.parent().ok_or_else(|| {
                            BrokerOpError::WorktreeRootUnavailable {
                                path: reservation.worktree_root.clone(),
                                reason: "reserved worktree root has no parent before binding"
                                    .into(),
                            }
                        })?,
                        &expected_parent,
                    )
                    .map_err(|reason| {
                        BrokerOpError::WorktreeRootUnavailable {
                            path: reservation.worktree_root.clone(),
                            reason: format!(
                                "worktree-root parent changed before binding: {reason}"
                            ),
                        }
                    })?;
                    Ok(())
                })
                .and_then(|()| {
                    self.store
                        .complete_fresh_repository_worktree_binding(
                            &identity,
                            &reservation_digest,
                            &root_identity_json,
                        )
                        .map(|_| ())
                        .map_err(BrokerOpError::from)
                })
                .and_then(|()| {
                    let expected_root: BoundDirectoryIdentity = serde_json::from_str(
                        &root_identity_json,
                    )
                    .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
                        path: reservation.worktree_root.clone(),
                        reason: format!(
                            "created worktree-root identity is invalid after binding: {error}"
                        ),
                    })?;
                    require_bound_directory_identity(&reservation.worktree_root, &expected_root)
                        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                            path: reservation.worktree_root.clone(),
                            reason: format!(
                                "created worktree-root identity changed after binding: {reason}"
                            ),
                        })?;
                    require_bound_directory_identity(
                        reservation.worktree_root.parent().ok_or_else(|| {
                            BrokerOpError::WorktreeRootUnavailable {
                                path: reservation.worktree_root.clone(),
                                reason: "reserved worktree root has no parent after binding".into(),
                            }
                        })?,
                        &expected_parent,
                    )
                    .map_err(|reason| {
                        BrokerOpError::WorktreeRootUnavailable {
                            path: reservation.worktree_root.clone(),
                            reason: format!("worktree-root parent changed after binding: {reason}"),
                        }
                    })?;
                    Ok(())
                });
                if let Err(error) = completion {
                    if let Err(recovery_error) =
                        self.store.mark_repository_worktree_recovery_required(
                            &identity.bootstrap_nonce,
                            &reservation_digest,
                        )
                    {
                        crate::warn_unrecorded(
                            "retain incomplete fresh worktree-root binding as recovery required",
                            Err::<(), _>(recovery_error),
                        );
                    }
                    return Err(error);
                }
                self.storage_context
                    .initialize_preparation_cache_root(&self.repo)?;
                self.validate_bound_repository_worktree_root()?
                    .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                        path: reservation.worktree_root.clone(),
                        reason: "root binding completed but could not be reopened".into(),
                    })?;
                Ok(WorktreePlacement {
                    root: reservation.worktree_root,
                    source: reservation.source,
                    outside_repository: reservation.source
                        != WorktreeRootSource::RepositoryFallback,
                    fallback_reason,
                })
            }
            Err(error) => {
                if let Err(recovery_error) = self.store.mark_repository_worktree_recovery_required(
                    &identity.bootstrap_nonce,
                    &reservation_digest,
                ) {
                    crate::warn_unrecorded(
                        "retain failed fresh worktree-root reservation as recovery required",
                        Err::<(), _>(recovery_error),
                    );
                }
                Err(error)
            }
        }
    }

    pub(super) fn admit_fresh_worktree_root_registration(
        &self,
        root: &Path,
    ) -> Result<crate::worktree_registry::RegistrationAdmission, BrokerOpError> {
        crate::worktree_registry::admit(&self.host_operation_database_path()?, root).map_err(
            |error| BrokerOpError::WorktreeRootUnavailable {
                path: root.to_path_buf(),
                reason: format!("cannot retain worktree storage discovery: {error}"),
            },
        )
    }
}
