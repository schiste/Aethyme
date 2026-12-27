//! The worktree root a repository is bound to.

use super::*;

impl Broker {
    pub fn worktree_root_plan(&self) -> Result<WorktreeRootPlan, BrokerOpError> {
        self.storage_context.ensure_valid()?;
        let git_common_dir = self.main_git_common_dir()?;
        let mut context = self.storage_context.clone();
        if let Some(root) = &self.worktree_root_override {
            context.worktree_root_override = Some(root.clone());
            context.worktree_root_environment_override = None;
        }
        let mut plan =
            plan_worktree_root_with_context(&self.main_root, Some(&git_common_dir), &context);
        let binding = self.store.repository_worktree_binding()?;
        if binding.state == crate::store::repository_binding::RepositoryWorktreeBindingState::Bound
            && let Some(root) = binding.worktree_root
        {
            plan.preferred_root = Some(root);
            plan.preferred_source = binding.root_source;
            plan.preferred_outside_repository = plan
                .preferred_root
                .as_deref()
                .is_some_and(|root| !self.path_is_inside_repository(root));
            plan.host_state_fallback_root = None;
            plan.preferred_unavailable_reason = None;
            plan.root_container = if binding.root_layout
                == Some(
                    crate::store::repository_binding::RepositoryWorktreeRootLayout::KeyedContainer,
                ) {
                plan.preferred_root
                    .as_ref()
                    .and_then(|root| root.parent().map(Path::to_path_buf))
            } else {
                None
            };
        }
        Ok(plan)
    }

    /// Verify the durable root binding before any startup or root-dependent
    /// operation writes. `None` means the database is readable but still
    /// needs an explicit fresh reservation or legacy adoption.
    pub(crate) fn validate_bound_repository_worktree_root(
        &self,
    ) -> Result<Option<PathBuf>, BrokerOpError> {
        use crate::store::repository_binding::RepositoryWorktreeBindingState;

        let binding = self.store.repository_worktree_binding()?;
        if binding.state != RepositoryWorktreeBindingState::Bound {
            return Ok(None);
        }
        let refusal = |reason: String| BrokerOpError::WorktreeRootUnavailable {
            path: binding
                .worktree_root
                .clone()
                .unwrap_or_else(|| self.main_root.join(".aethyme/worktrees")),
            reason,
        };
        let repository_root = binding
            .repository_root
            .as_deref()
            .ok_or_else(|| refusal("bound record has no repository root".into()))?;
        let git_common_dir = binding
            .git_common_dir
            .as_deref()
            .ok_or_else(|| refusal("bound record has no Git common directory".into()))?;
        let repository_key = binding
            .repository_key
            .as_deref()
            .ok_or_else(|| refusal("bound record has no repository key".into()))?;
        let database_path = binding
            .broker_db_path
            .as_deref()
            .ok_or_else(|| refusal("bound record has no broker database path".into()))?;
        let root = binding
            .worktree_root
            .as_deref()
            .ok_or_else(|| refusal("bound record has no worktree root".into()))?;
        let stored_parent = binding
            .parent_identity_json
            .as_deref()
            .ok_or_else(|| refusal("bound record has no parent identity".into()))?;
        let stored_root = binding
            .worktree_identity_json
            .as_deref()
            .ok_or_else(|| refusal("bound record has no worktree identity".into()))?;
        let current_repository_root = self
            .main_root
            .canonicalize()
            .map_err(|error| refusal(format!("cannot verify repository root: {error}")))?;
        let current_git_common_dir = self
            .main_git_common_dir()?
            .canonicalize()
            .map_err(|error| refusal(format!("cannot verify Git common directory: {error}")))?;
        let current_repository_key = crate::host_state::repository_key(
            &current_repository_root,
            Some(&current_git_common_dir),
        );
        let current_database_path = self
            .store
            .db_path()
            .canonicalize()
            .map_err(|error| refusal(format!("cannot verify broker database path: {error}")))?;
        if repository_root != current_repository_root
            || git_common_dir != current_git_common_dir
            || repository_key != current_repository_key
            || database_path != current_database_path
        {
            return Err(refusal(
                "stored repository or database identity differs from this checkout".into(),
            ));
        }
        let root_metadata = std::fs::symlink_metadata(root)
            .map_err(|error| refusal(format!("cannot inspect bound worktree root: {error}")))?;
        if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
            return Err(refusal(
                "bound worktree root is not a real directory".into(),
            ));
        }
        let canonical_root = root.canonicalize().map_err(|error| {
            refusal(format!("cannot canonicalize bound worktree root: {error}"))
        })?;
        if canonical_root != root {
            return Err(refusal(
                "bound worktree root no longer has its recorded canonical path".into(),
            ));
        }
        verify_private_worktree_root_permissions(root).map_err(|reason| {
            refusal(format!(
                "cannot verify bound worktree-root permissions: {reason}"
            ))
        })?;
        let parent = root
            .parent()
            .ok_or_else(|| refusal("bound worktree root has no parent".into()))?;
        let observed_parent = bound_directory_identity(parent)
            .map_err(|reason| refusal(format!("cannot verify bound root parent: {reason}")))?;
        let observed_root = bound_directory_identity(root)
            .map_err(|reason| refusal(format!("cannot verify bound root identity: {reason}")))?;
        let expected_parent: BoundDirectoryIdentity = serde_json::from_str(stored_parent)
            .map_err(|error| refusal(format!("stored parent identity is invalid: {error}")))?;
        let expected_root: BoundDirectoryIdentity = serde_json::from_str(stored_root)
            .map_err(|error| refusal(format!("stored worktree identity is invalid: {error}")))?;
        if !expected_parent.same_object_ignoring_device(&observed_parent)
            || !expected_root.same_object_ignoring_device(&observed_root)
            || (expected_parent.device == expected_root.device)
                != (observed_parent.device == observed_root.device)
        {
            return Err(refusal(
                "bound worktree root or parent identity changed".into(),
            ));
        }
        // Device numbers are scoped to one mount: macOS renumbers a volume when
        // it reconnects. Only the registry, which saved the volume UUID, can
        // tell that from a different volume mounted at the same path.
        let device_renumbered = observed_root.device != expected_root.device;
        let expected_marker = WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: current_repository_key.clone(),
            repository_root: current_repository_root.clone(),
        };
        self.verify_worktree_root_marker(&root.join(WORKTREE_ROOT_MARKER), &expected_marker)?;
        let host_database = self.host_operation_database_path()?;
        crate::worktree_registry::verify_exact_registration(
            &host_database,
            root,
            &expected_marker,
            binding.root_source.ok_or_else(|| {
                refusal("bound record has no recorded worktree-root source".into())
            })?,
        )
        .map_err(|error| refusal(format!("cannot verify worktree-root registration: {error}")))?;
        if device_renumbered {
            crate::worktree_registry::verify_registration_saved_root_volume(
                &host_database,
                root,
                &expected_marker,
            )
            .map_err(|error| {
                refusal(format!(
                    "bound worktree root device number changed and cannot be proven to be the same volume: {error}"
                ))
            })?;
        }
        Ok(Some(root.to_path_buf()))
    }

    /// Require a verified durable root before an operation plans or mutates
    /// repository worktree storage. An unbound database remains usable for
    /// operations that do not depend on this root; current config and
    /// environment are never treated as proof of an existing root.
    pub(crate) fn require_bound_repository_worktree_root(
        &self,
        operation: &str,
    ) -> Result<PathBuf, BrokerOpError> {
        use crate::store::repository_binding::RepositoryWorktreeBindingState;

        let binding = self.store.repository_worktree_binding()?;
        let path = binding
            .worktree_root
            .clone()
            .unwrap_or_else(|| self.main_root.join(".aethyme/worktrees"));
        let reason = match binding.state {
            RepositoryWorktreeBindingState::Bound => {
                return self
                    .validate_bound_repository_worktree_root()?
                    .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                        path,
                        reason: format!("{operation} requires a verified worktree-root binding"),
                    });
            }
            RepositoryWorktreeBindingState::LegacyUnbound => {
                "legacy root requires explicit digest-confirmed binding plan/apply"
            }
            RepositoryWorktreeBindingState::FreshUnbound => {
                "fresh root requires an explicit root-creating broker operation"
            }
            RepositoryWorktreeBindingState::FreshReserved
            | RepositoryWorktreeBindingState::RecoveryRequired => {
                "root reservation is incomplete; automatic fallback is disabled. Inspect `aethyme broker advanced worktree-root recovery plan`, then apply only its exact digest-confirmed supported prefix"
            }
        };
        Err(BrokerOpError::WorktreeRootUnavailable {
            path,
            reason: format!("{operation} is unavailable: {reason}"),
        })
    }
}
