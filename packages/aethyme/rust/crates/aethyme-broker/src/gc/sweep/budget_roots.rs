//! The budget and roots of a sweep.

use super::*;

impl Broker {
    pub(in super::super) fn artifact_sweep_budget(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
    ) -> (u64, crate::disk_headroom::SweepUrgency) {
        let main_root = self.main_root().to_path_buf();
        let roots = self.artifact_sweep_budget_roots(scope);
        let required_headroom_bytes =
            artifact_sweep_headroom_threshold(policy.artifact_sweep_headroom_bytes);
        // One free-space sample per filesystem: many hundreds of session
        // roots may share the same mounted volume.
        let mut sampled_devices = BTreeSet::new();
        let mut urgency = crate::disk_headroom::SweepUrgency::Routine;
        for path in roots {
            let Some(existing) = path.ancestors().find(|ancestor| ancestor.exists()) else {
                continue;
            };
            #[cfg(unix)]
            let device = {
                use std::os::unix::fs::MetadataExt;
                let Ok(metadata) = std::fs::metadata(existing) else {
                    continue;
                };
                metadata.dev()
            };
            #[cfg(not(unix))]
            let device = existing.to_path_buf();
            if !sampled_devices.insert(device) {
                continue;
            }
            let headroom =
                crate::disk_headroom::available_headroom_at_or_above_for(&main_root, &path);
            if crate::disk_headroom::sweep_urgency_with_inodes(
                headroom.map(|value| value.bytes),
                required_headroom_bytes,
                headroom.and_then(|value| value.inodes),
                crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
            ) == crate::disk_headroom::SweepUrgency::Pressured
            {
                urgency = crate::disk_headroom::SweepUrgency::Pressured;
                break;
            }
        }
        (
            artifact_sweep_budget_ms(policy.artifact_sweep_budget_ms, scope, urgency),
            urgency,
        )
    }

    pub(in super::super) fn artifact_sweep_budget_roots(
        &mut self,
        scope: ArtifactSweepScope,
    ) -> BTreeSet<PathBuf> {
        let main_root = self.main_root().to_path_buf();
        let bounded_worktree_roots = match scope {
            ArtifactSweepScope::Inline
            | ArtifactSweepScope::Drain
            | ArtifactSweepScope::FinishDrain => {
                let context = self.storage_context();
                let plan = crate::broker::lifecycle::plan_worktree_root_with_context(
                    &main_root,
                    context.git_common_dir.as_deref(),
                    context,
                );
                artifact_sweep_worktree_roots_from_plan(&plan)
            }
            ArtifactSweepScope::AutomaticContinuation | ArtifactSweepScope::ClosedSession(_) => {
                Vec::new()
            }
        };
        let session_worktree_roots = if scope == ArtifactSweepScope::AutomaticContinuation {
            self.store()
                .session_worktree_paths()
                .unwrap_or_default()
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let preparation_cache_roots = if matches!(scope, ArtifactSweepScope::ClosedSession(_)) {
            Vec::new()
        } else if scope == ArtifactSweepScope::AutomaticContinuation {
            self.preparation_cache_root_bindings_for_maintenance()
                .unwrap_or_default()
                .into_iter()
                .map(|binding| binding.path)
                .collect::<Vec<_>>()
        } else {
            self.storage_context()
                .preparation_cache_root_binding()
                .ok()
                .flatten()
                .map(|binding| vec![binding.path])
                .unwrap_or_default()
        };
        let closed_session_worktree_root = match scope {
            ArtifactSweepScope::ClosedSession(session_id) => self
                .store()
                .session(session_id)
                .ok()
                .map(|session| PathBuf::from(session.worktree_path)),
            _ => None,
        };
        artifact_sweep_budget_roots_for_scope(
            scope,
            &main_root,
            &bounded_worktree_roots,
            &session_worktree_roots,
            &preparation_cache_roots,
            closed_session_worktree_root.as_deref(),
        )
    }

    /// Reclaim build caches from one just-closed session while retaining its
    /// checkout and branch. The periodic sweep cadence does not delay this
    /// targeted pass.
    pub(crate) fn reclaim_closed_session_artifacts(
        &mut self,
        session_id: i64,
    ) -> Result<ArtifactSweepOutcome, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        self.sweep_artifacts_autonomously(&policy, ArtifactSweepScope::ClosedSession(session_id))
    }
}
