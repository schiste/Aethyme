//! Preparation cache root bindings for worktree volumes.

use super::*;

impl Broker {
    pub(crate) fn worktree_volume_preparation_cache_root_bindings(
        &self,
    ) -> Result<Vec<crate::broker::PreparationCacheRootBinding>, BrokerOpError> {
        let git_common_dir =
            self.repo
                .git_common_dir()
                .map_err(|error| BrokerOpError::InvalidStorageContext {
                    reason: format!("cannot inspect repository Git common directory: {error}")
                        .into_boxed_str(),
                })?;
        Self::capture_worktree_volume_preparation_cache_roots(
            &self.main_root,
            &git_common_dir,
            &self.storage_context,
        )
    }

    pub(crate) fn preparation_cache_root_bindings_for_maintenance(
        &self,
    ) -> Result<Vec<crate::broker::PreparationCacheRootBinding>, BrokerOpError> {
        let mut bindings = self
            .storage_context
            .preparation_cache_root_binding()?
            .into_iter()
            .collect::<Vec<_>>();
        bindings.extend(self.worktree_volume_preparation_cache_root_bindings()?);
        bindings.sort_by(|left, right| left.path.cmp(&right.path));
        bindings.dedup_by(|left, right| left.path == right.path);
        Ok(bindings)
    }

    /// Discover only already-present worktree-volume cache roots beneath the
    /// repository's captured, marker-bound placement candidates. Missing children
    /// are ordinary absence; an existing child that cannot be proved belongs to
    /// this repository makes the maintenance inventory incomplete.
    pub(crate) fn capture_worktree_volume_preparation_cache_roots(
        main_root: &Path,
        git_common_dir: &Path,
        context: &BrokerStorageContext,
    ) -> Result<Vec<crate::broker::PreparationCacheRootBinding>, BrokerOpError> {
        let plan = plan_worktree_root_with_context(main_root, Some(git_common_dir), context);
        if let Some(reason) = &plan.storage_context_refusal {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: reason.clone().into_boxed_str(),
            });
        }
        let marker = WorktreeRootMarker {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: plan.repository_key.clone(),
            repository_root: main_root.to_path_buf(),
        };
        let mut bindings = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for (placement_root, _) in worktree_root_candidates_for(&plan) {
            let cache_root = placement_root.join(WORKTREE_VOLUME_PREPARATION_CACHE_ROOT);
            match std::fs::symlink_metadata(&cache_root) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(BrokerOpError::InvalidStorageContext {
                        reason: format!(
                            "cannot inspect worktree-volume preparation-cache root {}: {error}",
                            cache_root.display()
                        )
                        .into_boxed_str(),
                    });
                }
                Ok(_) => {}
            }
            let Some(resource_db_path) = context.host_resource_db_path.as_deref() else {
                return Err(BrokerOpError::InvalidStorageContext {
                reason: format!(
                    "the broker's captured host-resource database path is unavailable for existing worktree-volume cache root {}",
                    cache_root.display()
                )
                .into_boxed_str(),
            });
            };
            let Some(binding) = capture_worktree_volume_preparation_cache_root(
                &placement_root,
                &marker,
                resource_db_path,
            )?
            else {
                continue;
            };
            binding.validate()?;
            if seen.insert(binding.path.clone()) {
                bindings.push(binding);
            }
        }
        bindings.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(bindings)
    }
}
