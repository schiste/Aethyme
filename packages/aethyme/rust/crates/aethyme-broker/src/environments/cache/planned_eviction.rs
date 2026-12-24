//! Evicting one planned build entry.

use super::{
    BUILDS, CACHE_DIRECTORY, PRUNE_WAIT, cache_gc_deadline, entries_in_use_until,
    planned_build_cache_lock, single_path_component,
};
use crate::environments::lifecycle::Lifecycle;
use std::path::Component;
use std::time::Instant;

impl Lifecycle {
    /// Evict one build a reviewed `broker gc apply` proposed (#1275), as
    /// prune would: under its key, never while in use, and only if nobody
    /// used it since the plan. `Ok(false)` when it is already gone.
    pub fn evict_planned_build(
        &mut self,
        candidate: &crate::GcEnvironmentCacheCandidate,
    ) -> Result<bool, String> {
        self.evict_planned_build_with(candidate, None, || Ok(()))
    }

    pub(super) fn evict_planned_build_with(
        &mut self,
        candidate: &crate::GcEnvironmentCacheCandidate,
        deadline: Option<Instant>,
        before_delete: impl FnOnce() -> Result<(), String>,
    ) -> Result<bool, String> {
        // A caller's own deadline (prune gives each entry a budget) is kept;
        // without one the plan-sized ceiling applies.
        let deadline = deadline.or_else(|| cache_gc_deadline(None));
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err("environment cache eviction exceeded its bounded deadline".into());
        }
        if !candidate.has_identity_bound_location() {
            return Err(format!(
                "{}: {}: saved environment-cache candidate lacks its planned filesystem identity",
                candidate.path,
                crate::retention::GC_ENVIRONMENT_CACHE_IDENTITY_MISSING
            ));
        }
        let environment_root =
            std::fs::canonicalize(&self.root).map_err(|error| error.to_string())?;
        let cache_root = environment_root.join(CACHE_DIRECTORY);
        let path = cache_root
            .join(BUILDS)
            .join(&candidate.repository)
            .join(&candidate.component)
            .join(&candidate.digest);
        if candidate.repository.is_empty()
            || candidate.component.is_empty()
            || candidate.digest.is_empty()
            || candidate.path != path.to_string_lossy().as_ref()
            || candidate.cache_root != cache_root.to_string_lossy().as_ref()
        {
            return Err(format!(
                "{}: the cache candidate has no valid identity-bound location",
                candidate.path
            ));
        }
        let builds = cache_root.join(BUILDS);
        let confined = path.strip_prefix(&builds).is_ok_and(|rest| {
            rest.components().count() == 3
                && rest.components().all(|c| matches!(c, Component::Normal(_)))
        });
        if !confined
            || !single_path_component(&candidate.repository)
            || !single_path_component(&candidate.component)
            || !single_path_component(&candidate.digest)
        {
            return Err(format!(
                "{}: not an environment build cache entry",
                candidate.path
            ));
        }
        let (lock_repository, expected_key) = planned_build_cache_lock(candidate)?;
        let wait = deadline.map_or(PRUNE_WAIT, |deadline| {
            deadline
                .saturating_duration_since(Instant::now())
                .min(PRUNE_WAIT)
        });
        if wait.is_zero() {
            return Err("environment cache eviction exceeded its bounded deadline".into());
        }
        let outcome = self.exclusive(lock_repository, expected_key, wait, |this| {
            let in_use = entries_in_use_until(&this.store, &this.root, deadline)?;
            if in_use.contains(&path) {
                return Err("in use".to_string());
            }
            let result = crate::resources::cache_gc_fs::remove_build(
                &environment_root,
                &cache_root,
                crate::resources::cache_gc_fs::CacheFsIdentity {
                    device: candidate.cache_root_device,
                    inode: candidate.cache_root_inode,
                },
                &candidate.repository,
                &candidate.component,
                &candidate.digest,
                crate::resources::cache_gc_fs::CacheFsIdentity {
                    device: candidate.entry_device,
                    inode: candidate.entry_inode,
                },
                Some(expected_key),
                candidate.last_used_at_ms,
                candidate.deletion_started,
                before_delete,
                deadline,
            )
            .map_err(|error| error.to_string())?;
            Ok(matches!(
                result,
                crate::resources::cache_gc_fs::DeleteOutcome::Removed
            ))
        });
        outcome.unwrap_or_else(|| {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                Err("environment cache eviction exceeded its bounded deadline".into())
            } else {
                Err("being built or used right now".into())
            }
        })
    }
}
