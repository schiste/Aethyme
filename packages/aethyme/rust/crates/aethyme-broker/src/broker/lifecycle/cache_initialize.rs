//! Initializing a volume cache root and passing the context to a child.

use super::*;

impl Broker {
    pub(crate) fn initialize_worktree_volume_preparation_cache_root(
        &self,
        worktree_path: &Path,
    ) -> Result<crate::broker::PreparationCacheRootBinding, BrokerOpError> {
        if self
            .storage_context
            .preparation_cache_root_override
            .is_some()
        {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "worktree-volume cache initialization cannot replace an explicit preparation-cache root".into(),
            });
        }
        let placement_root =
            worktree_path
                .parent()
                .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                    reason: "worktree path has no placement root".into(),
                })?;
        let _resource_db_path = self
            .storage_context
            .host_resource_db_path
            .as_deref()
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "the broker's captured host resource database path is unavailable".into(),
            })?;
        let placement_marker = WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: self.repository_worktree_key()?,
            repository_root: self.main_root.clone(),
        };
        let placement_guard =
            capture_worktree_placement_root_guard(placement_root, &placement_marker)?;
        crate::preparation::rotation_debt::ensure_preparation_cache_root_child(
            placement_root,
            WORKTREE_VOLUME_PREPARATION_CACHE_ROOT,
            &placement_guard.identity,
        )
        .map_err(|error| BrokerOpError::InvalidStorageContext {
            reason: format!(
                "cannot create or capture worktree-volume preparation-cache root under {}: {error}",
                placement_root.display()
            )
            .into_boxed_str(),
        })?;
        let cache_root = placement_root.join(WORKTREE_VOLUME_PREPARATION_CACHE_ROOT);
        let (canonical, identity, state, directory) = capture_preparation_cache_root(&cache_root)
            .map_err(|reason| {
            BrokerOpError::InvalidStorageContext {
                reason: format!(
                    "cannot capture worktree-volume preparation-cache root {}: {reason}",
                    cache_root.display()
                )
                .into_boxed_str(),
            }
        })?;
        let placement_identity = crate::preparation::rotation_debt::DirectoryIdentity::capture(
            placement_root,
        )
        .map_err(|error| BrokerOpError::InvalidStorageContext {
            reason: format!(
                "cannot verify worktree placement filesystem at {}: {error}",
                placement_root.display()
            )
            .into_boxed_str(),
        })?;
        let cache_root_identity = crate::preparation::rotation_debt::DirectoryIdentity::capture(
            &canonical,
        )
        .map_err(|error| BrokerOpError::InvalidStorageContext {
            reason: format!(
                "cannot verify worktree-volume preparation-cache filesystem at {}: {error}",
                canonical.display()
            )
            .into_boxed_str(),
        })?;
        if !placement_identity.same_filesystem(&cache_root_identity) {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "worktree-volume preparation-cache root is on a different filesystem from the worktree placement root".into(),
            });
        }
        validate_worktree_placement_root_guard(&placement_guard)?;
        let mut cache_context = self.storage_context.clone();
        cache_context.preparation_cache_root_override = Some(canonical);
        cache_context.preparation_cache_root_identity = Some(identity);
        cache_context.preparation_cache_root_state = Some(state);
        cache_context.preparation_cache_root_handle = Some(directory);
        cache_context.initialize_preparation_cache_root(&self.repo)?;
        validate_worktree_placement_root_guard(&placement_guard)?;
        let mut binding = cache_context
            .preparation_cache_root_binding()?
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason:
                    "initialized worktree-volume cache root has no captured host-resource database"
                        .into(),
            })?;
        binding
            .root_guard
            .as_mut()
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "initialized worktree-volume cache root has no retained guard".into(),
            })?
            .placement_root = Some(placement_guard);
        binding.validate()?;
        let worktree_identity = crate::preparation::rotation_debt::DirectoryIdentity::capture(
            worktree_path,
        )
        .map_err(|error| BrokerOpError::InvalidStorageContext {
            reason: format!(
                "cannot verify worktree filesystem at {}: {error}",
                worktree_path.display()
            )
            .into_boxed_str(),
        })?;
        let namespace_identity = crate::preparation::rotation_debt::DirectoryIdentity::capture(
            &binding.path,
        )
        .map_err(|error| BrokerOpError::InvalidStorageContext {
            reason: format!(
                "cannot verify preparation-cache namespace filesystem at {}: {error}",
                binding.path.display()
            )
            .into_boxed_str(),
        })?;
        if !worktree_identity.same_filesystem(&namespace_identity) {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "worktree-volume preparation-cache root is on a different filesystem from the worktree".into(),
            });
        }
        Ok(binding)
    }

    /// Bind a child command to the storage context captured by this broker.
    ///
    /// Call this before spawning a child that will operate on the same
    /// repository. The child receives a versioned, repository-bound context
    /// and rejects it if it cannot validate that context; this method does not
    /// grant permissions or create a child process.
    pub fn configure_storage_context_for_child(
        &self,
        command: &mut Command,
    ) -> Result<(), BrokerOpError> {
        self.storage_context.ensure_valid()?;
        set_command_path(
            command,
            "AETHYME_HOST_STATE_DIR",
            self.storage_context.host_state_dir.as_deref(),
        );
        set_command_path(
            command,
            "AETHYME_HOST_CACHE_DIR",
            self.storage_context.host_cache_dir.as_deref(),
        );
        set_command_path(
            command,
            PREPARATION_CACHE_ROOT_ENV,
            self.storage_context
                .preparation_cache_root_override
                .as_deref(),
        );
        let broker_database_path = self.store.db_path();
        if !broker_database_path.is_absolute() {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "broker database path for a child must be absolute".into(),
            });
        }
        set_command_path(command, "AETHYME_BROKER_DB", Some(broker_database_path));
        command.env(
            BROKER_OPEN_HOST_STATE_EXPLICIT_ENV,
            if self.storage_context.host_state_dir_is_explicit {
                "true"
            } else {
                "false"
            },
        );

        let mut child_context = self.storage_context.clone();
        child_context.host_operation_db_path = self
            .host_operation_db_path
            .clone()
            .or(child_context.host_operation_db_path.clone());
        set_command_path(
            command,
            BROKER_OPEN_HOST_OPERATION_DB_ENV,
            child_context.host_operation_db_path.as_deref(),
        );

        if let Some(path) = &self.worktree_root_override {
            command.env(BROKER_OPEN_WORKTREE_ROOT_ENV, path);
            command.env_remove("AETHYME_WORKTREE_ROOT");
            child_context.worktree_root_override = Some(path.clone());
            child_context.worktree_root_environment_override = None;
        } else if let Some(path) = &self.storage_context.worktree_root_override {
            command.env(BROKER_OPEN_WORKTREE_ROOT_ENV, path);
            command.env_remove("AETHYME_WORKTREE_ROOT");
            child_context.worktree_root_override = Some(path.clone());
            child_context.worktree_root_environment_override = None;
        } else {
            command.env_remove(BROKER_OPEN_WORKTREE_ROOT_ENV);
            set_command_path(
                command,
                "AETHYME_WORKTREE_ROOT",
                self.storage_context
                    .worktree_root_environment_override
                    .as_deref(),
            );
            child_context.worktree_root_override = None;
        }

        let collaboration_root = self
            .collaboration_state_override
            .as_deref()
            .map(|host_state| host_state.join("collaboration"))
            .or_else(|| self.storage_context.collaboration_state_dir.clone())
            .or_else(|| {
                (self.storage_context.host_state_dir_is_explicit)
                    .then(|| {
                        self.storage_context
                            .host_state_dir
                            .as_ref()
                            .map(|path| path.join("collaboration"))
                    })
                    .flatten()
            });
        set_command_path(
            command,
            BROKER_OPEN_COLLABORATION_ROOT_ENV,
            collaboration_root.as_deref(),
        );
        child_context.collaboration_state_dir = collaboration_root;
        let encoded = if child_context.preparation_cache_root_override.is_some() {
            CapturedBrokerStorageContextV4::encode(&child_context)?
        } else {
            CapturedBrokerStorageContextV2::encode(&child_context)?
        };
        command.env(BROKER_OPEN_STORAGE_CONTEXT_ENV, encoded);
        Ok(())
    }
}
