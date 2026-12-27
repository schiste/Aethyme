//! The preparation cache root a storage context pins.

use super::*;

impl BrokerStorageContext {
    pub(super) fn initialize_preparation_cache_root(
        &mut self,
        repo: &GitRepo,
    ) -> Result<(), BrokerOpError> {
        let Some(root) = self.preparation_cache_root_override.clone() else {
            return Ok(());
        };
        self.validate_preparation_cache_root_override()?;
        if matches!(
            self.preparation_cache_root_state.as_ref(),
            Some(crate::broker::PreparationCacheRootState::Marked {
                cache_root_identity: Some(_),
                ..
            })
        ) {
            return self.validate_preparation_cache_root_override();
        }
        let root_identity = self
            .preparation_cache_root_identity
            .clone()
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "preparation-cache root identity is unavailable".into(),
            })?;
        let root_handle = self
            .preparation_cache_root_handle
            .as_deref()
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "preparation-cache root handle is unavailable".into(),
            })?;
        let resource_db = self
            .host_resource_db_path
            .as_deref()
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "captured host-resource database is unavailable for preparation-cache initialization"
                    .into(),
            })?;
        let repository = crate::preparation::repository_identity_for_repo(repo);
        let request_id = preparation_root_request_id();
        let fingerprint = hex_digest(root.as_os_str().as_encoded_bytes());
        let request = crate::HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: request_id.clone(),
            repository: repository.clone(),
            worktree_fingerprint: fingerprint,
            run_id: request_id,
            ttl_seconds: 30,
            holder_pid: Some(std::process::id()),
            resources: crate::preparation::preparation_cache_exclusive_resources(&repository),
        };
        let mut coordinator = crate::HostResourceCoordinator::open(resource_db).map_err(|error| {
            BrokerOpError::InvalidStorageContext {
                reason: format!(
                    "cannot open captured host-resource DB for preparation-cache initialization: {error}"
                )
                .into_boxed_str(),
            }
        })?;
        let canonical_resource_db =
            canonical_coordinator_db_path(resource_db).map_err(|reason| {
                BrokerOpError::InvalidStorageContext {
                    reason: reason.into_boxed_str(),
                }
            })?;
        let grant = coordinator
            // A short queued wait, not zero: an earlier waiter may hold this
            // key for its turn while it is free, which used to succeed here.
            .acquire_with_wait(&request, crate::resources::BRIEF_ACQUIRE_QUEUE_WAIT, |_| {})
            .map_err(|error| BrokerOpError::InvalidStorageContext {
                reason: format!(
                    "cannot acquire the repository preparation-cache lease for root initialization: {error}"
                )
                .into_boxed_str(),
            })?;
        let initialize = crate::preparation::rotation_debt::initialize_preparation_cache_root(
            &root,
            &root_identity,
            root_handle,
            &canonical_resource_db,
            || preparation_cache_journal_has_rows(resource_db, &root),
        );
        let release = coordinator
            .release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
            .and_then(|released| {
                if released.lease_id == grant.lease.lease_id
                    && released.generation == grant.lease.generation
                    && released.state == crate::HostLeaseState::Released
                {
                    Ok(())
                } else {
                    Err(crate::HostResourceError::InvalidRequest(
                        "preparation-cache lease release returned a mismatched or unreleased lease"
                            .into(),
                    ))
                }
            });
        let initialized = match (initialize, release) {
            (Ok(initialized), Ok(())) => initialized,
            (Err(operation), Ok(())) => {
                return Err(BrokerOpError::InvalidStorageContext {
                    reason: format!("cannot initialize preparation-cache root: {operation}")
                        .into_boxed_str(),
                });
            }
            (Ok(_), Err(release)) => {
                return Err(BrokerOpError::InvalidStorageContext {
                    reason: format!(
                        "preparation-cache root initialization completed but its host-resource lease release is uncertain: {release}"
                    )
                    .into_boxed_str(),
                });
            }
            (Err(operation), Err(release)) => {
                return Err(BrokerOpError::InvalidStorageContext {
                    reason: format!(
                        "preparation-cache root initialization failed ({operation}) and its host-resource lease release is uncertain ({release})"
                    )
                    .into_boxed_str(),
                });
            }
        };
        if initialized.root_identity != root_identity {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "preparation-cache root identity changed during initialization".into(),
            });
        }
        self.preparation_cache_root_state =
            Some(crate::broker::PreparationCacheRootState::Marked {
                coordinator_db_path: initialized.coordinator_db_path.clone(),
                nonce: initialized.nonce,
                cache_root_identity: Some(initialized.cache_root_identity),
            });
        self.validate_preparation_cache_root_override()
    }

    pub(super) fn validate_preparation_cache_root_override(&self) -> Result<(), BrokerOpError> {
        match (
            self.preparation_cache_root_override.as_deref(),
            self.preparation_cache_root_identity.as_deref(),
            self.preparation_cache_root_state.as_ref(),
            self.preparation_cache_root_handle.as_deref(),
        ) {
            (None, None, None, None) => Ok(()),
            (Some(root), Some(identity), Some(state), Some(directory)) => {
                validate_captured_preparation_cache_root(
                    root,
                    identity,
                    state,
                    self.host_resource_db_path.as_deref(),
                    directory,
                )
            }
            _ => Err(BrokerOpError::InvalidStorageContext {
                reason: "captured preparation-cache root state is incomplete".into(),
            }),
        }?;
        if let Some(crate::broker::PreparationCacheRootState::Marked {
            coordinator_db_path,
            ..
        }) = self.preparation_cache_root_state.as_ref()
        {
            let captured_resource_db = self.host_resource_db_path.as_deref().ok_or_else(|| {
                BrokerOpError::InvalidStorageContext {
                    reason: "marked preparation-cache root has no captured host-resource database"
                        .into(),
                }
            })?;
            let canonical =
                canonical_coordinator_db_path(captured_resource_db).map_err(|reason| {
                    BrokerOpError::InvalidStorageContext {
                        reason: reason.into_boxed_str(),
                    }
                })?;
            if &canonical != coordinator_db_path {
                return Err(BrokerOpError::InvalidStorageContext {
                    reason: "captured host-resource database differs from the preparation-cache root binding"
                        .into(),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn preparation_cache_root_binding(
        &self,
    ) -> Result<Option<crate::broker::PreparationCacheRootBinding>, BrokerOpError> {
        self.ensure_valid()?;
        self.validate_preparation_cache_root_override()?;
        if let Some(root) = &self.preparation_cache_root_override {
            let (nonce, identity) = match self.preparation_cache_root_state.as_ref() {
                Some(crate::broker::PreparationCacheRootState::Marked {
                    coordinator_db_path: _,
                    nonce,
                    cache_root_identity: Some(identity),
                }) => (nonce.clone(), identity.clone()),
                Some(crate::broker::PreparationCacheRootState::Uninitialized)
                | Some(crate::broker::PreparationCacheRootState::Marked {
                    cache_root_identity: None,
                    ..
                }) => {
                    return Err(BrokerOpError::InvalidStorageContext {
                        reason: "preparation-cache root has not completed writable initialization"
                            .into(),
                    });
                }
                None => {
                    return Err(BrokerOpError::InvalidStorageContext {
                        reason: "preparation-cache root state is unavailable".into(),
                    });
                }
            };
            return Ok(Some(crate::broker::PreparationCacheRootBinding {
                path: preparation_cache_namespace_path(root, &nonce)?,
                identity: Some(identity),
                instance_nonce: Some(nonce),
                root_guard: Some(crate::broker::PreparationCacheRootGuard {
                    root_path: root.clone(),
                    root_identity: self.preparation_cache_root_identity.clone().ok_or_else(
                        || BrokerOpError::InvalidStorageContext {
                            reason: "captured preparation-cache root identity is unavailable"
                                .into(),
                        },
                    )?,
                    state: self.preparation_cache_root_state.clone().ok_or_else(|| {
                        BrokerOpError::InvalidStorageContext {
                            reason: "captured preparation-cache root state is unavailable".into(),
                        }
                    })?,
                    captured_resource_db_path: self.host_resource_db_path.clone().ok_or_else(
                        || BrokerOpError::InvalidStorageContext {
                            reason: "captured host-resource database is unavailable".into(),
                        },
                    )?,
                    root_handle: self.preparation_cache_root_handle.clone().ok_or_else(|| {
                        BrokerOpError::InvalidStorageContext {
                            reason: "captured preparation-cache root handle is unavailable".into(),
                        }
                    })?,
                    placement_root: None,
                }),
            }));
        }
        Ok(self
            .host_resource_db_path
            .as_deref()
            .and_then(Path::parent)
            .map(|parent| crate::broker::PreparationCacheRootBinding {
                path: parent.join("preparation-cache"),
                identity: None,
                instance_nonce: None,
                root_guard: None,
            }))
    }

    #[cfg(test)]
    pub(crate) fn preparation_cache_root(&self) -> Result<Option<PathBuf>, BrokerOpError> {
        Ok(self
            .preparation_cache_root_binding()?
            .map(|binding| binding.path))
    }
}
