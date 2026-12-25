//! Preparing the worktree root before a session or submission.

use super::*;

impl Broker {
    /// Submission may create a root only after its non-root checks have
    /// passed. A fresh-unbound database can continue through preflight;
    /// legacy and incomplete bindings keep the existing refusal, and a bound
    /// root is validated immediately.
    pub(crate) fn check_submission_root_before_planning(&self) -> Result<(), BrokerOpError> {
        use crate::store::repository_binding::RepositoryWorktreeBindingState;

        if self.store.repository_worktree_binding()?.state
            == RepositoryWorktreeBindingState::FreshUnbound
        {
            return Ok(());
        }
        self.require_bound_repository_worktree_root("session submission")?;
        Ok(())
    }

    /// Submission is an explicit root-creating operation. Keep open, status,
    /// and adoption observational for an unbound repository; prepare a fresh
    /// root only after session, checkout, policy, and plan validation.
    pub(crate) fn prepare_worktree_root_for_submission(&mut self) -> Result<(), BrokerOpError> {
        use crate::store::repository_binding::RepositoryWorktreeBindingState;

        if self.store.repository_worktree_binding()?.state
            == RepositoryWorktreeBindingState::FreshUnbound
        {
            self.prepare_broker_worktree_root()?;
        }
        self.require_bound_repository_worktree_root("session submission")?;
        Ok(())
    }

    pub(in super::super) fn prepare_broker_worktree_root(
        &mut self,
    ) -> Result<WorktreePlacement, BrokerOpError> {
        use crate::store::repository_binding::RepositoryWorktreeBindingState;

        let binding = self.store.repository_worktree_binding()?;
        match binding.state {
            RepositoryWorktreeBindingState::Bound => {
                let root = self
                    .validate_bound_repository_worktree_root()?
                    .ok_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                        path: self.main_root.clone(),
                        reason: "bound root identity is unavailable".into(),
                    })?;
                return Ok(WorktreePlacement {
                    root,
                    source: binding.root_source.ok_or_else(|| {
                        BrokerOpError::WorktreeRootUnavailable {
                            path: self.main_root.clone(),
                            reason: "bound record has no worktree-root source".into(),
                        }
                    })?,
                    outside_repository: binding.root_source
                        != Some(WorktreeRootSource::RepositoryFallback),
                    fallback_reason: None,
                });
            }
            RepositoryWorktreeBindingState::LegacyUnbound => {
                return Err(BrokerOpError::WorktreeRootUnavailable {
                    path: self.main_root.join(".aethyme/worktrees"),
                    reason: "legacy repository has no reviewed worktree-root binding; inspect `aethyme broker advanced worktree-root`, then use the explicit binding plan/apply workflow".into(),
                });
            }
            RepositoryWorktreeBindingState::FreshReserved
            | RepositoryWorktreeBindingState::RecoveryRequired => {
                return Err(BrokerOpError::WorktreeRootUnavailable {
                    path: binding.worktree_root.unwrap_or_else(|| self.main_root.clone()),
                    reason: "fresh worktree-root reservation is incomplete; automatic fallback is disabled. Inspect `aethyme broker advanced worktree-root recovery plan`, then apply only its exact digest-confirmed supported prefix".into(),
                });
            }
            RepositoryWorktreeBindingState::FreshUnbound => {}
        }

        let plan = self.worktree_root_plan()?;
        let candidates = worktree_root_candidates_for(&plan);
        let strict_override = matches!(
            plan.preferred_source,
            Some(WorktreeRootSource::EnvironmentOverride | WorktreeRootSource::LibraryOverride)
        );
        let mut fallback_reason = if plan.preferred_source
            == Some(WorktreeRootSource::RepositoryConfig)
            && let Some(reason) = &plan.preferred_unavailable_reason
        {
            Some(format!("configured worktree root is unavailable: {reason}"))
        } else if plan.preferred_source.is_none() {
            Some(
                "no per-user host-state directory is available; set AETHYME_WORKTREE_ROOT to a writable external base"
                    .into(),
            )
        } else {
            plan.preferred_unavailable_reason.clone()
        };
        let mut last_error = None;
        for (path, source) in candidates {
            let bootstrap_lock =
                match self.prepare_missing_default_fresh_root_parent(&plan, &path, source) {
                    Ok(lock) => lock,
                    Err(error) if strict_override => return Err(error),
                    Err(error) => {
                        let reason = match source {
                            WorktreeRootSource::RepositoryConfig => {
                                format!("configured worktree root is unavailable: {error}")
                            }
                            WorktreeRootSource::HostState
                                if plan.preferred_source
                                    == Some(WorktreeRootSource::RepositoryConfig) =>
                            {
                                fallback_reason.unwrap_or_else(|| error.to_string())
                            }
                            _ => error.to_string(),
                        };
                        fallback_reason = Some(reason);
                        last_error = Some(error);
                        continue;
                    }
                };
            let candidate = match self.preflight_fresh_worktree_root(&plan, &path, source) {
                Ok(candidate) => candidate,
                Err(error) if strict_override => return Err(error),
                Err(error) => {
                    let reason = match source {
                        WorktreeRootSource::RepositoryConfig => {
                            format!("configured worktree root is unavailable: {error}")
                        }
                        WorktreeRootSource::HostState
                            if plan.preferred_source
                                == Some(WorktreeRootSource::RepositoryConfig) =>
                        {
                            fallback_reason.unwrap_or_else(|| error.to_string())
                        }
                        _ => error.to_string(),
                    };
                    fallback_reason = Some(reason);
                    last_error = Some(error);
                    continue;
                }
            };
            return self.reserve_and_create_fresh_worktree_root(
                candidate,
                fallback_reason,
                bootstrap_lock,
            );
        }
        Err(
            last_error.unwrap_or_else(|| BrokerOpError::WorktreeRootUnavailable {
                path: plan.legacy_fallback_root,
                reason: "no worktree-root candidates are available".into(),
            }),
        )
    }
}
