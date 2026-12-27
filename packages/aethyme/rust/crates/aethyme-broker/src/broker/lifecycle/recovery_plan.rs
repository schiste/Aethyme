//! Planning the recovery of a half-created worktree root.

use super::*;

impl Broker {
    pub(super) fn build_fresh_root_recovery_plan(
        &self,
        binding: crate::store::repository_binding::RepositoryWorktreeBinding,
        registry: crate::worktree_registry::FreshRootRegistryObservation,
    ) -> Result<FreshRootRecoveryPlan, BrokerOpError> {
        use crate::store::repository_binding::RepositoryWorktreeBindingState;
        use crate::worktree_registry::FreshRootRegistryState;

        let refuse = |path: &Path, reason: String| BrokerOpError::WorktreeRootUnavailable {
            path: path.to_path_buf(),
            reason,
        };
        if !matches!(
            binding.state,
            RepositoryWorktreeBindingState::FreshReserved
                | RepositoryWorktreeBindingState::RecoveryRequired
        ) {
            return Err(refuse(
                &self.main_root,
                format!(
                    "fresh-root recovery requires an incomplete reservation, found {:?}",
                    binding.state
                ),
            ));
        }
        let (identity, root, layout, source, parent_identity) = fresh_root_recovery_identity(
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
        let root_inventory = fresh_root_recovery_inventory(&root, &marker).map_err(|reason| {
            refuse(
                &root,
                format!("cannot inspect reserved root for recovery: {reason}"),
            )
        })?;
        let (can_apply, refusal) = match (root_inventory.state, registry.state) {
            (
                FreshRootRecoveryPathState::Missing | FreshRootRecoveryPathState::Empty,
                FreshRootRegistryState::MissingDatabase,
            ) => (true, None),
            (
                FreshRootRecoveryPathState::Missing | FreshRootRecoveryPathState::Empty,
                FreshRootRegistryState::ExistingNoTargetRow,
            ) => {
                let available = registry
                    .row_count
                    .is_some_and(|count| count < crate::worktree_registry::MAX_RECORDS);
                if available {
                    (true, None)
                } else {
                    (
                        false,
                        Some("worktree registry is full; recovery will not create the root or prune existing rows".into()),
                    )
                }
            }
            (
                FreshRootRecoveryPathState::Missing | FreshRootRecoveryPathState::Empty,
                FreshRootRegistryState::ExactTargetRow,
            ) => {
                return Err(refuse(
                    &root,
                    "target registry row without its exact ownership marker is not a supported recovery prefix".into(),
                ));
            }
            (FreshRootRecoveryPathState::ExactMarker, FreshRootRegistryState::MissingDatabase) => {
                return Err(refuse(
                    &root,
                    "an exact marker with a missing registry database is not a valid durable prefix".into(),
                ));
            }
            (
                FreshRootRecoveryPathState::ExactMarker,
                FreshRootRegistryState::ExistingNoTargetRow,
            ) => {
                if root_inventory.cargo.is_some() {
                    return Err(refuse(
                        &root,
                        "Cargo defaults cannot precede the durable target registry row".into(),
                    ));
                }
                let available = registry
                    .row_count
                    .is_some_and(|count| count < crate::worktree_registry::MAX_RECORDS);
                if available {
                    (true, None)
                } else {
                    (
                        false,
                        Some(
                            "worktree registry is full; recovery will not prune existing rows"
                                .into(),
                        ),
                    )
                }
            }
            (FreshRootRecoveryPathState::ExactMarker, FreshRootRegistryState::ExactTargetRow) => {
                (true, None)
            }
        };
        let expected_marker_bytes = fresh_root_recovery_marker_bytes(&marker)
            .map_err(|reason| refuse(&root, format!("cannot encode expected marker: {reason}")))?;
        let expected_marker_bytes_sha256 = hex_digest(&expected_marker_bytes);
        let binding_bytes = canonical_json_value_bytes(&binding).map_err(|error| {
            refuse(
                &root,
                format!("cannot encode the exact binding row: {error}"),
            )
        })?;
        let binding_record_sha256 = hex_digest(&binding_bytes);
        let host_operation_database = self.host_operation_database_path()?;
        let mut plan = FreshRootRecoveryPlan {
            schema_version: 1,
            binding,
            repository_root: identity.repository_root,
            repository_key: identity.repository_key,
            broker_database: identity.broker_db_path,
            host_operation_database,
            worktree_root: root,
            layout,
            source,
            parent_identity,
            root_inventory,
            registry,
            expected_marker_bytes_sha256,
            binding_record_sha256,
            can_apply,
            refusal,
            digest: String::new(),
        };
        let digest_input = FreshRootRecoveryDigestInput {
            schema_version: plan.schema_version,
            binding: &plan.binding,
            repository_root: &plan.repository_root,
            repository_key: &plan.repository_key,
            broker_database: &plan.broker_database,
            host_operation_database: &plan.host_operation_database,
            worktree_root: &plan.worktree_root,
            layout: plan.layout,
            source: plan.source,
            parent_identity: &plan.parent_identity,
            root_inventory: &plan.root_inventory,
            registry: &plan.registry,
            expected_marker_bytes_sha256: &plan.expected_marker_bytes_sha256,
            binding_record_sha256: &plan.binding_record_sha256,
            can_apply: plan.can_apply,
            refusal: &plan.refusal,
        };
        let bytes = canonical_json_value_bytes(digest_input).map_err(|error| {
            refuse(
                &plan.worktree_root,
                format!("cannot encode fresh-root recovery plan: {error}"),
            )
        })?;
        plan.digest = hex_digest(&bytes);
        Ok(plan)
    }

    pub(crate) fn fresh_worktree_root_recovery_plan(
        &self,
    ) -> Result<FreshRootRecoveryPlan, BrokerOpError> {
        let binding = self.store.repository_worktree_binding()?;
        let (identity, root, _layout, source, _parent_identity) = fresh_root_recovery_identity(
            &binding,
            &self.main_root,
            &self.repo,
            self.store.db_path(),
        )?;
        let marker = WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: identity.repository_key,
            repository_root: identity.repository_root,
        };
        let host_operation_database = self.host_operation_database_path()?;
        let registry = crate::worktree_registry::plan_fresh_root_registry_recovery(
            &host_operation_database,
            &root,
            &marker,
            source,
        )
        .map_err(|error| BrokerOpError::WorktreeRootUnavailable {
            path: root.clone(),
            reason: format!("cannot inspect worktree registry for recovery: {error}"),
        })?;
        self.build_fresh_root_recovery_plan(binding, registry)
    }
}
