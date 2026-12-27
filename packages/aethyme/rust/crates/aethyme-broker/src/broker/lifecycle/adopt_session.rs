//! Registering an adopted checkout as a session.

use super::*;

impl Broker {
    pub(super) fn adopt_with_options_and_context_inner(
        &mut self,
        worktree: &Path,
        task: Option<&str>,
        options: AdoptOptions,
        agent_identity: Option<&str>,
        context: SessionContext,
    ) -> Result<AdoptReport, BrokerOpError> {
        // For an existing session, keep the established bounded default
        // refresh and comparison, but do it before task/liveness changes.
        let prefetched_default_branch = if options.mode == AdoptMode::Reuse {
            let checkout = GitRepo::discover(worktree)?;
            let worktree_path = checkout.root().to_string_lossy().into_owned();
            if let Some(session) = self.store.session_for_worktree(&worktree_path)? {
                let (drift, note, refresh) = self.reused_session_drift(&session);
                Some(ReusePrefetchedDefaultBranch {
                    session_id: session.id,
                    drift,
                    note,
                    refresh,
                })
            } else {
                None
            }
        } else {
            None
        };
        let mut report = self.adopt_with_options_and_context_unrefreshed(
            worktree,
            task,
            options,
            agent_identity,
            context,
            prefetched_default_branch,
        )?;
        // A --reuse request that created a new adopted row had no session
        // to preflight. Preserve the existing drift report for that path.
        if report.outcome != AdoptOutcome::Reused {
            let (drift, note, _) = self.reused_session_drift(&report.session);
            report.default_branch = drift;
            report.default_branch_note = note;
        }
        Ok(report)
    }

    fn adopt_with_options_and_context_unrefreshed(
        &mut self,
        worktree: &Path,
        task: Option<&str>,
        options: AdoptOptions,
        agent_identity: Option<&str>,
        context: SessionContext,
        prefetched_default_branch: Option<ReusePrefetchedDefaultBranch>,
    ) -> Result<AdoptReport, BrokerOpError> {
        let context = self.session_context(context);
        if options.sync_integration && options.mode != AdoptMode::Reuse {
            return Err(BrokerOpError::ReuseSyncRequiresReuse);
        }
        // All ownership changes in this repository share one cross-process
        // claim. Rediscover after acquiring it because cleanup may have
        // removed or replaced this checkout while this caller was waiting.
        let observed_checkout = GitRepo::discover(worktree)?;
        let observed_root = observed_checkout.root().to_path_buf();
        let _lifecycle_claim = self.claim_worktree_lifecycle()?;
        let checkout = GitRepo::discover(worktree)?;
        if checkout.root() != observed_root.as_path() {
            return Err(GitError::UntrustedOutput {
                detail: "worktree path changed while waiting for its lifecycle claim".into(),
            }
            .into());
        }
        let branch = checkout.current_branch()?;
        let worktree_path = checkout.root().to_string_lossy().into_owned();
        let existing = self.store.session_for_worktree(&worktree_path)?;
        if options.mode == AdoptMode::New
            && let Some(existing) = &existing
        {
            return Err(BrokerOpError::SessionExistsForWorktree {
                id: existing.id,
                status: existing.status.as_str(),
                task: existing
                    .task
                    .as_deref()
                    .map(|task| format!(", task: {task:?}"))
                    .unwrap_or_default(),
            });
        }
        let planned_paths = normalize_planned_paths(&options.planned_paths)?;
        let mut integration_sync = None;
        let mut outcome = AdoptOutcome::Created;
        let mut replaced_session_id = None;

        if let Some(existing) = existing {
            match options.mode {
                AdoptMode::Reuse => {
                    let prefetched = prefetched_default_branch
                        .as_ref()
                        .filter(|prefetched| prefetched.session_id == existing.id)
                        .ok_or_else(|| BrokerOpError::SessionSyncRefused {
                            reason: "the session changed while reuse freshness was being prepared; retry the task handoff".into(),
                        })?;
                    let freshness = self.revalidate_reuse_base(
                        &checkout,
                        &existing,
                        options.sync_integration,
                        prefetched,
                    )?;
                    integration_sync = freshness.integration_sync.clone();
                    let refreshed_base = integration_sync
                        .as_ref()
                        .map(|sync| sync.after_head.as_str())
                        .or(freshness.refresh_diff_base.as_deref());
                    let checkout_moved_to = freshness.checkout_moved_to.as_deref();
                    let foreign_files = checkout.untracked_paths().map_err(|error| {
                        match checkout_moved_to {
                            Some(commit) => reuse_freshness_refusal(format!(
                                "the checkout was advanced to {commit}, but foreign-file discovery failed ({error}); retry reuse after inspecting the checkout"
                            )),
                            None => error.into(),
                        }
                    })?;
                    let integration_drift = Some(
                        self.adopt_integration_drift(&checkout, existing.id, false)
                            .map_err(|error| match checkout_moved_to {
                                Some(commit) => reuse_freshness_refusal(format!(
                                    "the checkout was advanced to {commit}, but the integration report could not be completed ({error}); retry reuse after inspecting the checkout"
                                )),
                                None => error,
                            })?,
                    );
                    let session_result = self
                        .store
                        .reuse_session_with_context_and_leases_and_base_observation(
                            crate::store::SessionReuseOptions {
                                id: existing.id,
                                task,
                                diff_base: refreshed_base,
                                agent_identity,
                                context: &context,
                                planned_paths: &planned_paths,
                                base_observation: Some(&freshness.observation),
                            },
                        );
                    let session = session_result.map_err(|error| match checkout_moved_to {
                        Some(commit) => reuse_freshness_refusal(format!(
                            "the checkout was advanced to {commit}, but the session/task update was not persisted ({error}); the task and base record remain unchanged, so retry reuse after inspecting the checkout"
                        )),
                        None => error.into(),
                    })?;
                    self.store
                        .set_session_foreign_files(session.id, &foreign_files)
                        .map_err(|error| {
                            let state = checkout_moved_to
                                .map(|commit| format!("the checkout and session/task update reached {commit}"))
                                .unwrap_or_else(|| "the session/task update succeeded".into());
                            reuse_freshness_refusal(format!(
                                "{state}, but foreign-file bookkeeping failed ({error}); retry reuse to refresh it"
                            ))
                        })?;
                    let planned_explicit_leases = self
                        .planned_explicit_leases(session.id, &planned_paths)
                        .map_err(|error| {
                            reuse_freshness_refusal(format!(
                                "reuse updated the session task, but lease reporting failed ({error}); retry reuse to refresh the report"
                            ))
                        })?;
                    let preparation = self.preparation_status(session.id).map_err(|error| {
                        reuse_freshness_refusal(format!(
                            "reuse updated the session task, but preparation status could not be read ({error}); retry reuse to refresh the report"
                        ))
                    })?;
                    let (default_branch, default_branch_note) = self
                        .default_branch_after_reuse(&checkout, &session, prefetched, &freshness);
                    let lease_overlaps = self.planned_lease_overlaps(session.id, &planned_paths);
                    return Ok(AdoptReport {
                        session,
                        outcome: AdoptOutcome::Reused,
                        integration_drift,
                        integration_sync,
                        base_freshness: Some(freshness.report),
                        planned_explicit_leases,
                        lease_overlaps,
                        preparation,
                        renamed_targets: Vec::new(),
                        default_branch,
                        default_branch_note,
                        carried_ownership: None,
                    });
                }
                AdoptMode::ReplaceStale => {
                    outcome = AdoptOutcome::Replaced;
                    replaced_session_id = Some(existing.id);
                }
                AdoptMode::New => {
                    return Err(BrokerOpError::SessionExistsForWorktree {
                        id: existing.id,
                        status: existing.status.as_str(),
                        task: existing
                            .task
                            .as_deref()
                            .map(|t| format!(", task: {t:?}"))
                            .unwrap_or_default(),
                    });
                }
            }
        }

        // Non-reuse adoption does not move the checkout. Capture its ownership
        // and foreign-file state only after the reuse branch has completed, so
        // a reused checkout that was fast-forwarded never records stale data.
        let diff_base = checkout.head_commit().ok();
        let repository_contract = self.capture_repository_contract(checkout.root(), false)?;
        let foreign_files = checkout.untracked_paths()?;

        // Issue #294: the same protection reuse gives a live session's
        // baseline, for the session this adoption succeeds. Without it a
        // close followed by adopt silently disowned every unsubmitted commit.
        let predecessor = match replaced_session_id {
            Some(id) => Some(self.store.session(id)?),
            None => self.store.closed_session_for_worktree(&worktree_path)?,
        };
        let carried_ownership = match (predecessor.as_ref(), diff_base.as_deref()) {
            (Some(previous), Some(head)) if previous.branch == branch => {
                self.carried_ownership(previous, head)
            }
            _ => None,
        };
        let ownership_base = carried_ownership
            .as_ref()
            .map(|carried| carried.baseline.clone())
            .or_else(|| diff_base.clone());
        let adopted_base_observation =
            ownership_base
                .clone()
                .or_else(|| diff_base.clone())
                .map(|target_commit| crate::broker::SessionBaseObservation {
                    schema_version: 1,
                    target_ref: "adopted_baseline".into(),
                    target_commit,
                    evidence: None,
                    observed_at_ms: Some(crate::clock::epoch_ms()),
                    promote_branch: crate::merge::PromoteConfig::load(&self.main_root).branch,
                    default_ref: None,
                });
        let new_session = NewSession {
            worktree_path,
            branch,
            origin: SessionOrigin::Adopted,
            task: task.map(str::to_string),
            adoption_base: ownership_base.clone(),
            adopted_head: diff_base.clone(),
            diff_base: ownership_base,
            repository_contract: Some(repository_contract),
            pid: None,
            command: None,
            log_path: None,
            agent_identity: agent_identity.map(str::to_string),
        };
        let session = match (replaced_session_id, adopted_base_observation.as_ref()) {
            (Some(replaced_session_id), Some(observation)) => self
                .store
                .replace_session_with_context_and_leases_and_base_observation(
                    crate::store::SessionReplacementOptions {
                        replaced_id: replaced_session_id,
                        new: &new_session,
                        context: &context,
                        planned_paths: &planned_paths,
                        base_observation: Some(observation),
                    },
                )?,
            (Some(replaced_session_id), None) => {
                self.store.replace_session_with_context_and_leases(
                    replaced_session_id,
                    &new_session,
                    &context,
                    &planned_paths,
                )?
            }
            (None, Some(observation)) => self
                .store
                .register_session_with_context_and_leases_and_base_observation(
                    &new_session,
                    &context,
                    &planned_paths,
                    observation,
                )?,
            (None, None) => self.store.register_session_with_context_and_leases(
                &new_session,
                &context,
                &planned_paths,
            )?,
        };
        self.store
            .set_session_foreign_files(session.id, &foreign_files)?;
        // Computed for every adopt, not only reuse. Adopting a worktree that
        // already has commits records the current HEAD as the baseline, so those
        // commits are not session-owned and submit will not replay them. Saying
        // nothing here is what turns that into a JSON archaeology exercise at
        // submit time (issue #144).
        let integration_drift = Some(self.adopt_integration_drift(
            &checkout,
            session.id,
            options.mode == AdoptMode::Reuse,
        )?);
        let planned_explicit_leases = self.planned_explicit_leases(session.id, &planned_paths)?;
        let preparation = self.preparation_status(session.id)?;
        // Reported here because this is before a replay is attempted; failing
        // later looks like a plain modify/delete conflict (issue #145).
        let renamed_targets = self.session_renamed_targets(session.id).unwrap_or_default();
        let lease_overlaps = self.planned_lease_overlaps(session.id, &planned_paths);
        Ok(AdoptReport {
            session,
            outcome,
            integration_drift,
            integration_sync,
            base_freshness: None,
            planned_explicit_leases,
            lease_overlaps,
            preparation,
            renamed_targets,
            default_branch: None,
            default_branch_note: None,
            carried_ownership,
        })
    }
}
