//! Applying a reviewed recovery plan.

use super::*;

impl Broker {
    pub(super) fn apply_fresh_worktree_root_recovery_with_checkpoint_and_sync_and_marker_file(
        &mut self,
        confirmed_digest: &str,
        mut checkpoint: impl FnMut(FreshRootRecoveryApplyCheckpoint, &Path) -> Result<(), String>,
        mut sync_directory: impl FnMut(&Path, &BoundDirectoryIdentity) -> Result<(), String>,
        mut sync_marker_file: impl FnMut(
            &Path,
            &WorktreeRootMarker,
            &BoundDirectoryIdentity,
            &crate::worktree_registry::RecoveryArtifactIdentity,
        ) -> Result<(), String>,
    ) -> Result<(), BrokerOpError> {
        let _binding_lock =
            crate::store::fresh_database::acquire_repository_binding_lock_for_explicit_recovery(
                &self.main_root,
                self.store.db_path(),
            )?;
        let binding = self.store.repository_worktree_binding()?;
        let (identity, root, _layout, source, parent_identity) = fresh_root_recovery_identity(
            &binding,
            &self.main_root,
            &self.repo,
            self.store.db_path(),
        )?;
        let marker = WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: identity.repository_key.clone(),
            repository_root: identity.repository_root.clone(),
        };
        let host_operation_database = self.host_operation_database_path()?;
        let mut registry_guard = crate::worktree_registry::begin_fresh_root_registry_recovery(
            &host_operation_database,
            &root,
            &marker,
            source,
        )
        .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
            path: root.clone(),
            reason: format!("cannot lock and inspect worktree registry for recovery: {error}"),
        })?;
        let plan = self.build_fresh_root_recovery_plan(
            binding.clone(),
            registry_guard.observation().clone(),
        )?;
        if plan.digest != confirmed_digest {
            return Err(BrokerOpError::Store(
                crate::error::BrokerError::RepositoryWorktreeBindingConfirmationMismatch,
            ));
        }
        if !plan.can_apply {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: root,
                reason: plan
                    .refusal
                    .unwrap_or_else(|| "fresh-root recovery plan is not applicable".into()),
            });
        }
        if plan.registry.state != crate::worktree_registry::FreshRootRegistryState::MissingDatabase
        {
            registry_guard
                .check_capacity_before_marker()
                .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: format!("recovery preflight refused before root writes: {error}"),
                })?;
        }
        #[cfg(test)]
        let _ = checkpoint(
            FreshRootRecoveryApplyCheckpoint::PlanConfirmed,
            &plan.worktree_root,
        );
        let current_inventory = fresh_root_recovery_inventory(&plan.worktree_root, &marker)
            .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("reserved root changed after plan review: {reason}"),
            })?;
        if current_inventory != plan.root_inventory {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: "reserved root inventory changed after plan review".into(),
            });
        }

        let mut expected_root_identity = plan.root_inventory.root_identity.clone();
        if plan.root_inventory.state == FreshRootRecoveryPathState::Missing {
            let parent = plan.worktree_root.parent().ok_or_else(|| {
                BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: "reserved root has no parent".into(),
                }
            })?;
            if bound_directory_identity(parent).as_ref() != Ok(&parent_identity) {
                return Err(BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: "reserved root parent identity changed before creation".into(),
                });
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = std::fs::DirBuilder::new();
                builder.mode(0o700);
                builder.create(&plan.worktree_root).map_err(|error| {
                    BrokerOpError::WorktreeRootUnavailable {
                        path: plan.worktree_root.clone(),
                        reason: format!("cannot create reserved root without replacement: {error}"),
                    }
                })?;
            }
            #[cfg(not(unix))]
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: "fresh-root recovery requires Unix no-follow directory creation".into(),
            });
            let created_identity =
                bound_directory_identity(&plan.worktree_root).map_err(|reason| {
                    BrokerOpError::WorktreeRootUnavailable {
                        path: plan.worktree_root.clone(),
                        reason: format!(
                            "cannot capture newly created recovery root identity: {reason}"
                        ),
                    }
                })?;
            crate::host_state::protect_host_state_path(&plan.worktree_root, true).map_err(
                |error| BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: format!("cannot protect recovered root: {error}"),
                },
            )?;
            #[cfg(test)]
            let _ = checkpoint(
                FreshRootRecoveryApplyCheckpoint::RootCreated,
                &plan.worktree_root,
            );
            verify_private_worktree_root_permissions(&plan.worktree_root).map_err(|reason| {
                BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: format!("cannot verify recovered root permissions: {reason}"),
                }
            })?;
            require_bound_directory_identity(&plan.worktree_root, &created_identity).map_err(
                |reason| BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: format!(
                        "newly created recovery root changed during protection: {reason}"
                    ),
                },
            )?;
            expected_root_identity = Some(created_identity);
            sync_directory(parent, &parent_identity).map_err(|reason| {
                BrokerOpError::WorktreeRootUnavailable {
                    path: parent.to_path_buf(),
                    reason: format!("cannot sync recovered root name: {reason}"),
                }
            })?;
        }

        let root_identity =
            expected_root_identity.ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: "reviewed recovery root has no exact directory identity".into(),
            })?;
        let parent =
            plan.worktree_root
                .parent()
                .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: "reserved root has no parent".into(),
                })?;
        sync_directory(parent, &parent_identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: format!("cannot sync reviewed recovery root parent: {reason}"),
            }
        })?;
        checkpoint(
            FreshRootRecoveryApplyCheckpoint::BeforeRegistryInitialization,
            &plan.worktree_root,
        )
        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: plan.worktree_root.clone(),
            reason: format!("recovery checkpoint refused before registry initialization: {reason}"),
        })?;
        require_bound_directory_identity(&plan.worktree_root, &root_identity).map_err(
            |reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("reserved root changed before registry initialization: {reason}"),
            },
        )?;

        if registry_guard.observation().state
            == crate::worktree_registry::FreshRootRegistryState::MissingDatabase
        {
            registry_guard
                .ensure_initialized_after_root()
                .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: format!(
                        "cannot durably initialize the missing recovery registry: {error}"
                    ),
                })?;
        }
        #[cfg(test)]
        let _ = checkpoint(
            FreshRootRecoveryApplyCheckpoint::RegistryInitialized,
            &plan.worktree_root,
        );
        require_bound_directory_identity(&plan.worktree_root, &root_identity).map_err(
            |reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("reserved root changed during registry initialization: {reason}"),
            },
        )?;
        registry_guard
            .check_capacity_before_marker()
            .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("recovery capacity check failed before marker creation: {error}"),
            })?;
        require_bound_directory_identity(&plan.worktree_root, &root_identity).map_err(
            |reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("reserved root changed during recovery preflight: {reason}"),
            },
        )?;
        checkpoint(
            FreshRootRecoveryApplyCheckpoint::AfterRegistryInitializationBeforeMarker,
            &plan.worktree_root,
        )
        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: plan.worktree_root.clone(),
            reason: format!("recovery checkpoint refused after registry initialization: {reason}"),
        })?;
        require_bound_directory_identity(&plan.worktree_root, &root_identity).map_err(
            |reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("reserved root changed after registry initialization: {reason}"),
            },
        )?;

        let root_before_marker = fresh_root_recovery_inventory(&plan.worktree_root, &marker)
            .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("cannot recheck recovery root before marker creation: {reason}"),
            })?;
        if plan.root_inventory.state == FreshRootRecoveryPathState::ExactMarker {
            if root_before_marker != plan.root_inventory {
                return Err(BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: "exact marker root changed before registry completion".into(),
                });
            }
        } else if root_before_marker.state != FreshRootRecoveryPathState::Empty
            || root_before_marker.cargo.is_some()
            || root_before_marker.root_identity.as_ref() != Some(&root_identity)
        {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: "unmarked root identity or inventory changed before marker creation".into(),
            });
        }

        if plan.root_inventory.state == FreshRootRecoveryPathState::ExactMarker
            && let Some(cargo_inventory) = &plan.root_inventory.cargo
        {
            normalize_fresh_root_recovery_cargo(
                &plan.worktree_root,
                &root_identity,
                cargo_inventory,
            )
            .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.join(".cargo"),
                reason: format!("cannot finalize reviewed Cargo defaults before binding: {reason}"),
            })?;
        }

        let marker_file_identity =
            if plan.root_inventory.state == FreshRootRecoveryPathState::ExactMarker {
                plan.root_inventory.marker_identity.clone().ok_or_else(|| {
                    BrokerOpError::WorktreeRootUnavailable {
                        path: plan.worktree_root.join(WORKTREE_ROOT_MARKER),
                        reason: "reviewed exact marker has no file identity".into(),
                    }
                })?
            } else {
                create_fresh_root_recovery_marker(&plan.worktree_root, &marker, &root_identity)
                    .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                        path: plan.worktree_root.join(WORKTREE_ROOT_MARKER),
                        reason,
                    })?
            };
        #[cfg(test)]
        let _ = checkpoint(
            FreshRootRecoveryApplyCheckpoint::MarkerWritten,
            &plan.worktree_root,
        );
        require_bound_directory_identity(&plan.worktree_root, &root_identity).map_err(
            |reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("reserved root changed after marker publication: {reason}"),
            },
        )?;
        let marker_inventory = fresh_root_recovery_inventory(&plan.worktree_root, &marker)
            .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("cannot verify published recovery marker: {reason}"),
            })?;
        if marker_inventory.state != FreshRootRecoveryPathState::ExactMarker
            || marker_inventory.root_identity.as_ref() != Some(&root_identity)
            || marker_inventory.marker_identity.as_ref() != Some(&marker_file_identity)
        {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: "published marker does not belong to the reviewed recovery root".into(),
            });
        }
        sync_marker_file(
            &plan.worktree_root,
            &marker,
            &root_identity,
            &marker_file_identity,
        )
        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: plan.worktree_root.join(WORKTREE_ROOT_MARKER),
            reason: format!("cannot durably sync recovery marker file: {reason}"),
        })?;
        let synced_marker_inventory = fresh_root_recovery_inventory(&plan.worktree_root, &marker)
            .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: plan.worktree_root.clone(),
            reason: format!("cannot verify recovery marker after file sync: {reason}"),
        })?;
        if synced_marker_inventory.state != FreshRootRecoveryPathState::ExactMarker
            || synced_marker_inventory.root_identity.as_ref() != Some(&root_identity)
            || synced_marker_inventory.marker_identity.as_ref() != Some(&marker_file_identity)
        {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: "recovery marker changed during file sync".into(),
            });
        }
        sync_directory(&plan.worktree_root, &root_identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("cannot durably sync recovery marker namespace: {reason}"),
            }
        })?;
        checkpoint(
            FreshRootRecoveryApplyCheckpoint::MarkerDurablyPublishedBeforeRegistryRecord,
            &plan.worktree_root,
        )
        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: plan.worktree_root.clone(),
            reason: format!(
                "recovery stopped after marker durability and before registry record: {reason}"
            ),
        })?;
        require_bound_directory_identity(&plan.worktree_root, &root_identity).map_err(
            |reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("reserved root changed before registry record: {reason}"),
            },
        )?;
        registry_guard.record_exact_target().map_err(|error| {
            BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("cannot durably record recovered worktree root: {error}"),
            }
        })?;
        #[cfg(test)]
        let _ = checkpoint(
            FreshRootRecoveryApplyCheckpoint::RegistryRecorded,
            &plan.worktree_root,
        );
        require_bound_directory_identity(&plan.worktree_root, &root_identity).map_err(
            |reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("reserved root changed after registry record: {reason}"),
            },
        )?;
        let recorded_inventory = fresh_root_recovery_inventory(&plan.worktree_root, &marker)
            .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("cannot verify recovery root after registry record: {reason}"),
            })?;
        if recorded_inventory.state != FreshRootRecoveryPathState::ExactMarker
            || recorded_inventory.root_identity.as_ref() != Some(&root_identity)
            || registry_guard.observation().state
                != crate::worktree_registry::FreshRootRegistryState::ExactTargetRow
        {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: "durable registry row does not match the reviewed root marker and identity"
                    .into(),
            });
        }
        checkpoint(
            FreshRootRecoveryApplyCheckpoint::RegistryRowDurablyRecordedBeforeBinding,
            &plan.worktree_root,
        )
        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: plan.worktree_root.clone(),
            reason: format!(
                "recovery stopped after registry durability and before binding: {reason}"
            ),
        })?;
        require_bound_directory_identity(&plan.worktree_root, &root_identity).map_err(
            |reason| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("reserved root changed before binding completion: {reason}"),
            },
        )?;
        let parent =
            plan.worktree_root
                .parent()
                .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                    path: plan.worktree_root.clone(),
                    reason: "reserved root has no parent".into(),
                })?;
        require_bound_directory_identity(parent, &parent_identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: format!("reserved root parent changed before binding completion: {reason}"),
            }
        })?;
        sync_directory(parent, &parent_identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: format!("cannot sync recovered root parent before binding: {reason}"),
            }
        })?;
        require_bound_directory_identity(parent, &parent_identity).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: parent.to_path_buf(),
                reason: format!(
                    "reserved root parent changed while syncing before binding: {reason}"
                ),
            }
        })?;
        let root_identity_json = serde_json::to_string(&root_identity).map_err(|error| {
            BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: format!("cannot encode recovered root identity: {error}"),
            }
        })?;
        let reservation_digest = binding.reservation_digest.as_deref().ok_or_else(|| {
            BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root.clone(),
                reason: "fresh reservation has no digest".into(),
            }
        })?;
        self.store.complete_fresh_repository_worktree_binding(
            &identity,
            reservation_digest,
            &root_identity_json,
        )?;
        self.validate_bound_repository_worktree_root()?
            .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                path: plan.worktree_root,
                reason: "recovered root completed binding but did not validate".into(),
            })?;
        Ok(())
    }
}
