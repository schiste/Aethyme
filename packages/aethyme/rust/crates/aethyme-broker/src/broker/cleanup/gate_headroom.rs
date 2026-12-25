//! Disk headroom probes for gates.

use super::*;

impl Broker {
    /// Free space on volumes where gate work can write: repository state and
    /// logs, the broker database, the selected session-worktree root, the
    /// exact-tree verification slot, and managed build cache when configured.
    /// Each path is read at its nearest existing directory; this method does
    /// not create a missing root or cache.
    pub(in super::super) fn gate_headroom_probes(&self) -> Vec<PathBuf> {
        let mut probes = std::collections::BTreeSet::from([
            self.main_root.join(".aethyme"),
            self.store
                .db_path()
                .parent()
                .unwrap_or(&self.main_root)
                .to_path_buf(),
        ]);
        let worktree_root_plan = self.worktree_root_plan().ok();
        if let Some(plan) = &worktree_root_plan
            && let Some((root, _)) = crate::broker::lifecycle::worktree_root_candidates_for(plan)
                .into_iter()
                .find(|(root, source)| {
                    *source != crate::WorktreeRootSource::RepositoryFallback
                        && crate::verification::removable_volume_unavailable_reason(root).is_none()
                })
        {
            probes.insert(root);
        }
        let verification = worktree_root_plan.as_ref().map_or_else(
            || crate::verification::plan_slot_placement(&self.main_root, "merge-sim"),
            |plan| {
                crate::verification::plan_slot_placement_with_worktree_root_plan(
                    &self.main_root,
                    "merge-sim",
                    plan,
                )
            },
        );
        if crate::verification::removable_volume_unavailable_reason(&verification.directory)
            .is_none()
        {
            probes.insert(verification.directory);
        }

        let (uses_managed_cache, uses_host_resource_db) = crate::gates::load_gates(&self.main_root)
            .map(|gates| {
                (
                    gates.iter().any(|gate| gate.managed_cache.is_some()),
                    gates
                        .iter()
                        .any(|gate| !gate.resources.is_empty() || gate.managed_cache.is_some()),
                )
            })
            .unwrap_or_default();
        let gate_storage = self.storage_context().gate_storage_locations();
        if uses_managed_cache && let Some(cache) = gate_storage.gate_cache_dir() {
            probes.insert(cache);
        }
        if uses_host_resource_db && let Ok(database) = gate_storage.resource_db_path() {
            probes.insert(database.parent().unwrap_or(&self.main_root).to_path_buf());
        }
        probes.into_iter().collect()
    }

    pub(super) fn gate_headroom(&self) -> (GateHeadroom, bool) {
        let deadline = crate::git::active_git_deadline();
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return (GateHeadroom::default(), true);
        }
        let probes = self.gate_headroom_probes();
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return (GateHeadroom::default(), true);
        }
        let headroom = lowest_headroom_with(&probes, |probe| {
            crate::disk_headroom::available_headroom_at_or_above_for(&self.main_root, probe)
        });
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            (GateHeadroom::default(), true)
        } else {
            (headroom, false)
        }
    }
}
