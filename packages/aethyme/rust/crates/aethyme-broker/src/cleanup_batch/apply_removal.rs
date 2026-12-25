//! Applying a reviewed batch plan.

use super::*;

impl Broker {
    /// Revalidate the whole confirmation before the first side effect, then
    /// revalidate each selected item again under its ordinary archive guards.
    pub fn cleanup_resolve_batch_apply(
        &mut self,
        session_ids: &[i64],
        confirm: &str,
        allow_adopted: bool,
    ) -> Result<CleanupResolveBatchOutcome, BrokerOpError> {
        if confirm.len() != 64 || !confirm.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(BrokerOpError::CleanupResolveConfirmationNotSha256);
        }
        let plan = self.cleanup_resolve_batch_plan(session_ids, allow_adopted)?;
        if plan.digest != confirm {
            return Err(refused(
                0,
                "recovery batch confirmation changed; review the current exact-target plan",
            ));
        }
        let mut results = Vec::with_capacity(plan.targets.len());
        let mut remaining_session_ids = Vec::new();
        let mut removed_count = 0;
        for target in plan.targets {
            let session_id = target.session_id;
            if target.already_removed {
                let unchanged =
                    self.already_removed_batch_target(session_id)
                        .is_some_and(|current| {
                            current.worktree_path == target.worktree_path
                                && current.target_origin == target.target_origin
                        });
                if !unchanged {
                    remaining_session_ids.push(session_id);
                }
                results.push(CleanupResolveBatchResult {
                    session_id,
                    outcome: None,
                    already_removed: unchanged,
                    error: (!unchanged).then(|| {
                        "the previously removed target changed; review its current state".into()
                    }),
                });
                continue;
            }
            let result = match target.confirmation {
                Some(confirmation) => match self.cleanup_resolve_retirement_apply(
                    session_id,
                    &confirmation,
                    allow_adopted,
                ) {
                    Ok(outcome) => {
                        if outcome.worktree_removed {
                            removed_count += 1;
                        } else {
                            remaining_session_ids.push(session_id);
                        }
                        CleanupResolveBatchResult {
                            session_id,
                            outcome: Some(outcome),
                            already_removed: false,
                            error: None,
                        }
                    }
                    Err(error) => {
                        remaining_session_ids.push(session_id);
                        CleanupResolveBatchResult {
                            session_id,
                            outcome: None,
                            already_removed: false,
                            error: Some(error.to_string()),
                        }
                    }
                },
                None => {
                    remaining_session_ids.push(session_id);
                    CleanupResolveBatchResult {
                        session_id,
                        outcome: None,
                        already_removed: false,
                        error: target.blocker,
                    }
                }
            };
            results.push(result);
        }
        Ok(CleanupResolveBatchOutcome {
            schema_version: CLEANUP_RESOLVE_BATCH_SCHEMA_VERSION,
            plan_digest: plan.digest,
            results,
            removed_count,
            remaining_session_ids,
        })
    }
}
