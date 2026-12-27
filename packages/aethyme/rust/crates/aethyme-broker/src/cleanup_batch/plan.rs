//! Planning a batch, including targets already removed.

use super::*;

impl Broker {
    pub(super) fn already_removed_batch_target(
        &self,
        session_id: i64,
    ) -> Option<CleanupResolveBatchTarget> {
        let session = self.store_ref().session(session_id).ok()?;
        if session.status != SessionStatus::Cleaned
            || session.cleanup_state != SessionCleanupState::Cleaned
        {
            return None;
        }
        match std::fs::symlink_metadata(&session.worktree_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Some(CleanupResolveBatchTarget {
                    session_id,
                    worktree_path: Some(session.worktree_path),
                    target_origin: Some(session.origin),
                    confirmation: None,
                    already_removed: true,
                    preserved_file_bytes: None,
                    unlanded_commits: None,
                    blocker: None,
                })
            }
            _ => None,
        }
    }

    /// Plan compact recovery for an explicit set, including already delivered
    /// spawned checkouts. Planning is read-only and ignores no safety refusal.
    pub fn cleanup_resolve_batch_plan(
        &self,
        session_ids: &[i64],
        allow_adopted: bool,
    ) -> Result<CleanupResolveBatchPlan, BrokerOpError> {
        let ids = validated_targets(session_ids)?;
        // One complete read-only ownership/delivery observation for this plan.
        // Apply still obtains fresh per-item evidence under lifecycle guards.
        let context = self.cleanup_resolve_retirement_context()?;
        let mut targets = Vec::with_capacity(ids.len());
        for session_id in ids {
            if let Some(completed) = self.already_removed_batch_target(session_id) {
                targets.push(completed);
                continue;
            }
            let target = match self.cleanup_resolve_retirement_plan_with_context(
                session_id,
                allow_adopted,
                &context,
            ) {
                Ok(plan) => CleanupResolveBatchTarget {
                    session_id,
                    worktree_path: Some(plan.worktree_path),
                    target_origin: Some(plan.target_origin),
                    confirmation: Some(plan.digest),
                    already_removed: false,
                    preserved_file_bytes: Some(
                        plan.staged_patch_bytes
                            .saturating_add(plan.unstaged_patch_bytes)
                            .saturating_add(plan.untracked_bytes)
                            .saturating_add(plan.ignored_bytes),
                    ),
                    unlanded_commits: Some(plan.unlanded_commits.len()),
                    blocker: None,
                },
                Err(error) => CleanupResolveBatchTarget {
                    session_id,
                    worktree_path: None,
                    target_origin: None,
                    confirmation: None,
                    already_removed: false,
                    preserved_file_bytes: None,
                    unlanded_commits: None,
                    blocker: Some(error.to_string()),
                },
            };
            targets.push(target);
        }
        let repository_path = self.main_root().to_string_lossy().into_owned();
        let digest = batch_digest(&repository_path, allow_adopted, &targets);
        let ids = targets
            .iter()
            .map(|target| target.session_id.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let adopted_flag = if allow_adopted {
            " --allow-adopted"
        } else {
            ""
        };
        let apply_command = format!(
            "aethyme broker finish cleanup resolve {ids} --batch --archive{adopted_flag} --confirm {digest}"
        );
        Ok(CleanupResolveBatchPlan {
            schema_version: CLEANUP_RESOLVE_BATCH_SCHEMA_VERSION,
            digest,
            allow_adopted,
            repository_path,
            targets,
            apply_command,
        })
    }
}
