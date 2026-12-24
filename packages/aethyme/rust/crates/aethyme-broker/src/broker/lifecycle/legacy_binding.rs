//! Binding a worktree root that predates identity bindings.

use super::*;

pub(super) fn legacy_worktree_root_binding_digest(
    input: LegacyWorktreeRootBindingDigestInput<'_>,
) -> Result<String, serde_json::Error> {
    #[derive(serde::Serialize)]
    struct LegacyBindingDigestInput<'a> {
        schema_version: u32,
        repository_root: &'a Path,
        git_common_dir: &'a Path,
        repository_key: &'a str,
        broker_db_path: &'a Path,
        worktree_root: &'a Path,
        layout: &'a str,
        source: WorktreeRootSource,
        parent_identity: &'a str,
        worktree_identity: &'a str,
    }

    let payload = LegacyBindingDigestInput {
        schema_version: 1,
        repository_root: input.repository_root,
        git_common_dir: input.git_common_dir,
        repository_key: input.repository_key,
        broker_db_path: input.broker_db_path,
        worktree_root: input.worktree_root,
        layout: input.layout,
        source: input.source,
        parent_identity: input.parent_identity,
        worktree_identity: input.worktree_identity,
    };
    canonical_json_value_bytes(payload).map(|bytes| hex_digest(&bytes))
}

impl Broker {
    pub(crate) fn legacy_worktree_root_binding_plan(
        &self,
        requested_root: &Path,
        layout: crate::store::repository_binding::RepositoryWorktreeRootLayout,
    ) -> Result<LegacyWorktreeRootBindingPlan, BrokerOpError> {
        use crate::store::repository_binding::RepositoryWorktreeBindingState;

        let refusal = |path: &Path, reason: String| BrokerOpError::WorktreeRootUnavailable {
            path: path.to_path_buf(),
            reason,
        };
        let binding = self.store.repository_worktree_binding()?;
        if binding.state != RepositoryWorktreeBindingState::LegacyUnbound {
            return Err(refusal(
                requested_root,
                format!(
                    "explicit legacy adoption requires legacy_unbound state, found {:?}",
                    binding.state
                ),
            ));
        }
        let root = requested_root
            .canonicalize()
            .map_err(|error| refusal(requested_root, format!("cannot resolve root: {error}")))?;
        let root_identity = bound_directory_identity(&root)
            .map_err(|reason| refusal(&root, format!("cannot verify legacy root: {reason}")))?;
        verify_private_worktree_root_permissions(&root).map_err(|reason| {
            refusal(
                &root,
                format!("cannot verify legacy root permissions: {reason}"),
            )
        })?;
        let parent = root
            .parent()
            .ok_or_else(|| refusal(&root, "legacy root has no parent".into()))?;
        let parent_identity = bound_directory_identity(parent).map_err(|reason| {
            refusal(
                parent,
                format!("cannot verify legacy root parent: {reason}"),
            )
        })?;
        let repository_root = self.main_root.canonicalize().map_err(|error| {
            refusal(&self.main_root, format!("cannot verify checkout: {error}"))
        })?;
        let git_common_dir = self
            .main_git_common_dir()?
            .canonicalize()
            .map_err(|error| {
                refusal(
                    &self.main_root,
                    format!("cannot verify Git identity: {error}"),
                )
            })?;
        let repository_key =
            crate::host_state::repository_key(&repository_root, Some(&git_common_dir));
        let broker_db_path = self.store.db_path().canonicalize().map_err(|error| {
            refusal(
                self.store.db_path(),
                format!("cannot verify broker database: {error}"),
            )
        })?;
        let expected_marker = WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: repository_key.clone(),
            repository_root: repository_root.clone(),
        };
        self.verify_worktree_root_marker(&root.join(WORKTREE_ROOT_MARKER), &expected_marker)?;
        let source = crate::worktree_registry::registered_source(
            &self.host_operation_database_path()?,
            &root,
            &expected_marker,
        )
        .map_err(|error| {
            refusal(
                &root,
                format!("cannot verify retained root registration: {error}"),
            )
        })?;
        let parent_json = serde_json::to_string(&parent_identity)
            .map_err(|error| refusal(parent, format!("cannot encode parent identity: {error}")))?;
        let worktree_json = serde_json::to_string(&root_identity)
            .map_err(|error| refusal(&root, format!("cannot encode root identity: {error}")))?;
        let layout_name = match layout {
            crate::store::repository_binding::RepositoryWorktreeRootLayout::KeyedContainer => {
                "keyed_container"
            }
            crate::store::repository_binding::RepositoryWorktreeRootLayout::DirectRoot => {
                "direct_root"
            }
        };
        let digest = legacy_worktree_root_binding_digest(LegacyWorktreeRootBindingDigestInput {
            repository_root: &repository_root,
            git_common_dir: &git_common_dir,
            repository_key: &repository_key,
            broker_db_path: &broker_db_path,
            worktree_root: &root,
            layout: layout_name,
            source,
            parent_identity: &parent_json,
            worktree_identity: &worktree_json,
        })
        .map_err(|error| refusal(&root, format!("cannot encode legacy binding plan: {error}")))?;
        Ok(LegacyWorktreeRootBindingPlan {
            schema_version: 1,
            repository_root,
            git_common_dir,
            repository_key,
            broker_db_path,
            worktree_root: root,
            layout: layout_name.to_owned(),
            source,
            parent_identity,
            worktree_identity: root_identity,
            digest,
        })
    }

    pub(crate) fn apply_legacy_worktree_root_binding(
        &mut self,
        requested_root: &Path,
        layout: crate::store::repository_binding::RepositoryWorktreeRootLayout,
        confirmed_digest: &str,
    ) -> Result<(), BrokerOpError> {
        use crate::store::repository_binding::{
            LegacyRepositoryRootConfirmation, RepositoryWorktreeBindingState,
        };

        let _bootstrap_lock =
            crate::store::fresh_database::acquire_repository_binding_lock_for_explicit_recovery(
                &self.main_root,
                self.store.db_path(),
            )?;
        let binding = self.store.repository_worktree_binding()?;
        if binding.state != RepositoryWorktreeBindingState::LegacyUnbound {
            return Err(BrokerOpError::WorktreeRootUnavailable {
                path: requested_root.to_path_buf(),
                reason: format!(
                    "explicit legacy adoption requires legacy_unbound state, found {:?}",
                    binding.state
                ),
            });
        }
        let plan = self.legacy_worktree_root_binding_plan(requested_root, layout)?;
        if plan.digest != confirmed_digest {
            return Err(BrokerOpError::Store(
                crate::error::BrokerError::RepositoryWorktreeBindingConfirmationMismatch,
            ));
        }
        let confirmation = LegacyRepositoryRootConfirmation {
            repository_root: plan.repository_root,
            git_common_dir: plan.git_common_dir,
            repository_key: plan.repository_key,
            broker_db_path: plan.broker_db_path,
            worktree_root: plan.worktree_root,
            layout,
            source: plan.source,
            plan_digest: plan.digest,
            confirmed_digest: confirmed_digest.to_owned(),
            parent_identity_json: serde_json::to_string(&plan.parent_identity).map_err(
                |error| BrokerOpError::WorktreeRootUnavailable {
                    path: requested_root.to_path_buf(),
                    reason: format!("cannot encode parent identity: {error}"),
                },
            )?,
            worktree_identity_json: serde_json::to_string(&plan.worktree_identity).map_err(
                |error| BrokerOpError::WorktreeRootUnavailable {
                    path: requested_root.to_path_buf(),
                    reason: format!("cannot encode root identity: {error}"),
                },
            )?,
        };
        self.store.bind_legacy_repository_worktree(&confirmation)?;
        self.validate_bound_repository_worktree_root()?
            .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                path: requested_root.to_path_buf(),
                reason: "legacy root binding completed but did not validate".into(),
            })?;
        Ok(())
    }
}
