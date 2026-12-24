//! Checking a fresh worktree root before reserving it.

use super::*;

impl Broker {
    pub(super) fn preflight_fresh_worktree_root(
        &self,
        plan: &WorktreeRootPlan,
        requested_root: &Path,
        source: WorktreeRootSource,
    ) -> Result<FreshWorktreeRootCandidate, BrokerOpError> {
        let name =
            requested_root
                .file_name()
                .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                    path: requested_root.to_path_buf(),
                    reason: "worktree root path has no final component".into(),
                })?;
        let requested_parent =
            requested_root
                .parent()
                .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                    path: requested_root.to_path_buf(),
                    reason: "worktree root path has no parent".into(),
                })?;
        let parent = requested_parent.canonicalize().map_err(|error| {
            BrokerOpError::WorktreeRootUnavailable {
                path: requested_parent.to_path_buf(),
                reason: format!("fresh binding requires an existing root parent: {error}"),
            }
        })?;
        let parent_identity = bound_directory_identity(&parent).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: parent.clone(),
                reason: format!("cannot verify root parent before reservation: {reason}"),
            }
        })?;
        let root = parent.join(name);
        match std::fs::symlink_metadata(&root) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(BrokerOpError::WorktreeRootUnavailable {
                    path: root,
                    reason: "fresh binding refuses an existing root; legacy roots require explicit digest-confirmed adoption".into(),
                });
            }
            Err(error) => {
                return Err(BrokerOpError::WorktreeRootUnavailable {
                    path: root,
                    reason: format!("cannot inspect fresh root candidate: {error}"),
                });
            }
        }
        let require_external = source != WorktreeRootSource::RepositoryFallback;
        let min_free_bytes = self.configured_worktree_minimum(source)?;
        preflight_worktree_root(
            &self.main_root,
            &root,
            source,
            require_external,
            min_free_bytes,
            crate::verification::removable_volume_unavailable_reason,
            |candidate| {
                crate::disk_headroom::available_headroom_at_or_above_for(&self.main_root, candidate)
                    .map(|headroom| headroom.bytes)
            },
        )
        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: root.clone(),
            reason,
        })?;
        // A fresh root beneath another linked checkout would itself be a
        // write inside that checkout. Refuse it before reservation creates
        // the directory or ownership marker; the later destination check
        // still protects the actual worktree path.
        self.refuse_nested_worktree_path(&root)?;
        // `parent` and `root` are canonical; the plan keeps paths as configured,
        // which may reach them through a symlinked ancestor (macOS `/var`).
        let layout = if source != WorktreeRootSource::RepositoryFallback
            && source != WorktreeRootSource::LibraryOverride
            && (plan
                .root_container
                .as_deref()
                .is_some_and(|container| resolves_to(container, &parent))
                || plan
                    .host_state_fallback_root
                    .as_deref()
                    .is_some_and(|fallback| resolves_to(fallback, &root)))
        {
            crate::store::repository_binding::RepositoryWorktreeRootLayout::KeyedContainer
        } else {
            crate::store::repository_binding::RepositoryWorktreeRootLayout::DirectRoot
        };
        Ok(FreshWorktreeRootCandidate {
            root,
            parent_identity_json: serde_json::to_string(&parent_identity).map_err(|error| {
                BrokerOpError::WorktreeRootUnavailable {
                    path: parent,
                    reason: format!("cannot encode root-parent identity: {error}"),
                }
            })?,
            layout,
            source,
        })
    }

    /// Create only a missing, standard parent for an explicit fresh-root
    /// operation. Repository fallback may create `.aethyme`; a host-state
    /// candidate may create `worktrees` only beneath an existing captured
    /// host-state directory. Overrides and arbitrary configured roots remain
    /// strict, and an absent host-state base is never synthesized here.
    pub(super) fn prepare_missing_default_fresh_root_parent(
        &self,
        plan: &WorktreeRootPlan,
        requested_root: &Path,
        source: WorktreeRootSource,
    ) -> Result<Option<std::fs::File>, BrokerOpError> {
        let refusal = |path: &Path, reason: String| BrokerOpError::WorktreeRootUnavailable {
            path: path.to_path_buf(),
            reason,
        };

        let (parent, ancestor) = match source {
            WorktreeRootSource::RepositoryFallback => {
                let expected_parent = self.main_root.join(".aethyme");
                if requested_root != plan.legacy_fallback_root
                    || requested_root.parent() != Some(expected_parent.as_path())
                {
                    return Ok(None);
                }
                (expected_parent, self.main_root.clone())
            }
            WorktreeRootSource::HostState => {
                let Some(host_state) = self.storage_context.host_state_dir.as_deref() else {
                    return Ok(None);
                };
                let parent = host_state.join("worktrees");
                let expected_root = parent.join(&plan.repository_key);
                if requested_root != expected_root {
                    return Ok(None);
                }
                let host_state_metadata = match std::fs::symlink_metadata(host_state) {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        return Ok(None);
                    }
                    Err(error) => {
                        return Err(refusal(
                            host_state,
                            format!("cannot inspect captured host-state parent: {error}"),
                        ));
                    }
                };
                if host_state_metadata.file_type().is_symlink() || !host_state_metadata.is_dir() {
                    return Err(refusal(
                        host_state,
                        "captured host-state parent is not a real directory".into(),
                    ));
                }
                // The base itself is a real directory, so this only resolves
                // symlinks above it, such as macOS's /var or a relocated home.
                // Without it the base's name is not canonical, and placement
                // falls back into the repository. The binding records this
                // real path.
                let host_state = host_state.canonicalize().map_err(|error| {
                    refusal(
                        host_state,
                        format!("cannot resolve captured host-state parent: {error}"),
                    )
                })?;
                (host_state.join("worktrees"), host_state)
            }
            _ => return Ok(None),
        };

        match std::fs::symlink_metadata(&parent) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(refusal(
                        &parent,
                        "standard worktree-root parent is not a real directory".into(),
                    ));
                }
                bound_directory_identity(&parent).map_err(|reason| {
                    refusal(
                        &parent,
                        format!("cannot verify standard worktree-root parent: {reason}"),
                    )
                })?;
                return Ok(None);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(refusal(
                    &parent,
                    format!("cannot inspect standard worktree-root parent: {error}"),
                ));
            }
        }

        let ancestor = ancestor.as_path();
        let ancestor_identity = match bound_directory_identity(ancestor) {
            Ok(identity) => identity,
            Err(_reason) if source == WorktreeRootSource::HostState => {
                // A missing or redirected host-state base is not created or
                // repaired by worktree placement; the repository fallback
                // remains available to the candidate loop.
                return Ok(None);
            }
            Err(reason) => {
                return Err(refusal(
                    ancestor,
                    format!("cannot verify parent of standard worktree root: {reason}"),
                ));
            }
        };

        // A host-state base can be configured inside another linked checkout.
        // Refuse that owner before creating its standard worktrees parent.
        self.refuse_nested_worktree_path(&ancestor_identity.canonical_path)?;
        let minimum = self.configured_worktree_minimum(source)?;
        preflight_worktree_root(
            &self.main_root,
            requested_root,
            source,
            source != WorktreeRootSource::RepositoryFallback,
            minimum,
            crate::verification::removable_volume_unavailable_reason,
            |candidate| {
                crate::disk_headroom::available_headroom_at_or_above_for(&self.main_root, candidate)
                    .map(|headroom| headroom.bytes)
            },
        )
        .map_err(|reason| refusal(requested_root, reason))?;

        let bootstrap_lock = crate::store::fresh_database::acquire_repository_binding_lock(
            &self.main_root,
            self.store.db_path(),
        )?;
        let binding = self.store.repository_worktree_binding()?;
        fresh_root_identity(&binding, &self.main_root, &self.repo, self.store.db_path())?;
        if bound_directory_identity(ancestor).as_ref() != Ok(&ancestor_identity) {
            return Err(refusal(
                ancestor,
                "parent of standard worktree root changed before creation".into(),
            ));
        }
        match std::fs::symlink_metadata(&parent) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(refusal(
                    &parent,
                    "standard worktree-root parent appeared before exclusive creation".into(),
                ));
            }
            Err(error) => {
                return Err(refusal(
                    &parent,
                    format!("cannot recheck standard worktree-root parent: {error}"),
                ));
            }
        }
        // This is only the standard parent container. A crash before the
        // reservation may leave it empty; no root identity is inferred from
        // that directory, and the next explicit start revalidates it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = std::fs::DirBuilder::new();
            builder.mode(0o700);
            builder.create(&parent).map_err(|error| {
                refusal(
                    &parent,
                    format!("cannot create standard worktree-root parent: {error}"),
                )
            })?;
        }
        #[cfg(not(unix))]
        {
            return Err(refusal(
                &parent,
                "safe fresh worktree-root parent creation requires Unix no-follow checks".into(),
            ));
        }
        let parent_identity = bound_directory_identity(&parent).map_err(|reason| {
            refusal(&parent, format!("cannot verify created parent: {reason}"))
        })?;
        // This directory was created by the current process and must remain
        // owned by the same user as the verified parent.
        if parent_identity.uid != ancestor_identity.uid {
            return Err(refusal(
                &parent,
                "created worktree-root parent has a different owner".into(),
            ));
        }
        sync_bound_directory(&parent, &parent_identity)
            .map_err(|reason| refusal(&parent, format!("cannot sync created parent: {reason}")))?;
        sync_bound_directory(ancestor, &ancestor_identity)
            .map_err(|reason| refusal(ancestor, format!("cannot sync parent name: {reason}")))?;
        Ok(Some(bootstrap_lock))
    }
}
