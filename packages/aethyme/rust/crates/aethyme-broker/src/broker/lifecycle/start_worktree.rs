//! Starting a session with its own worktree.

use super::*;

impl Broker {
    /// Create a broker-owned worktree + branch for `task` without
    /// spawning a process. This is the preferred entrypoint for agents
    /// already running in an existing shell: the caller can `cd` into the
    /// returned path and continue with an isolated index and checkout.
    /// The caller here IS the agent that will work the worktree -- unlike
    /// [`Broker::start_agent`], no separate process is involved -- so
    /// `agent_identity` is its own identity for promote-commit credit.
    pub fn start_worktree(
        &mut self,
        task: &str,
        agent_identity: Option<&str>,
    ) -> Result<Session, BrokerOpError> {
        Ok(self
            .start_worktree_with_planned_paths(task, &[], agent_identity)?
            .session)
    }

    pub fn start_worktree_with_planned_paths(
        &mut self,
        task: &str,
        paths: &[String],
        agent_identity: Option<&str>,
    ) -> Result<StartReport, BrokerOpError> {
        self.start_worktree_with_planned_paths_and_context(
            task,
            paths,
            agent_identity,
            SessionContext::default(),
            None,
        )
    }

    pub fn start_worktree_with_planned_paths_and_context(
        &mut self,
        task: &str,
        paths: &[String],
        agent_identity: Option<&str>,
        context: SessionContext,
        explicit_base: Option<&str>,
    ) -> Result<StartReport, BrokerOpError> {
        self.start_worktree_with_planned_paths_and_context_timed(
            task,
            paths,
            agent_identity,
            context,
            explicit_base,
        )
        .map(|timed| timed.report)
    }

    pub(crate) fn start_worktree_with_planned_paths_and_context_timed(
        &mut self,
        task: &str,
        paths: &[String],
        agent_identity: Option<&str>,
        context: SessionContext,
        explicit_base: Option<&str>,
    ) -> Result<TimedStartReport<StartReport>, BrokerOpError> {
        let context = self.session_context(context);
        let planned_paths = normalize_planned_paths(paths)?;
        let CreatedSessionWorktree {
            mut phase_timings_ms,
            slug: _,
            branch,
            start_base,
            worktree,
            worktree_placement,
            selected_promote_branch,
            reservation,
        } = self.create_session_worktree(
            task,
            context.short_name.as_deref(),
            explicit_base,
            &planned_paths,
        )?;
        // Until this start's row and reports are done, inline nonblocking
        // lifecycle claims stay "busy", as when start held the lock throughout.
        let _decline_inline_claims = crate::file_lock::DeclineNonblockingLifecycleClaims::enter();
        let base = start_base.commit.clone();
        let base_observation = crate::broker::SessionBaseObservation::from_start_base(
            &start_base,
            selected_promote_branch,
        );
        let metadata_started = std::time::Instant::now();
        let worktree_instance_witness = capture_spawned_worktree_instance_witness(&worktree);
        let repository_contract = self.capture_repository_contract(worktree.root(), false)?;
        let new_session = NewSession {
            worktree_path: worktree.root().to_string_lossy().into_owned(),
            branch: branch.clone(),
            origin: SessionOrigin::Spawned,
            task: Some(task.to_string()),
            adoption_base: Some(base.clone()),
            adopted_head: Some(base.clone()),
            diff_base: Some(base.clone()),
            repository_contract: Some(repository_contract),
            pid: None,
            command: None,
            log_path: None,
            agent_identity: agent_identity.map(str::to_string),
        };
        let session = match self
            .store
            .register_spawned_session_with_context_and_leases_and_base_observation(
                &new_session,
                &context,
                &planned_paths,
                worktree_instance_witness.as_ref(),
                Some(&base_observation),
            ) {
            Ok(session) => session,
            Err(error) => {
                let worktree_path = worktree.root().to_path_buf();
                let removal = self.repo.worktree_remove_registered(&worktree_path, true);
                if let Err(removal_error) = removal {
                    return Err(BrokerOpError::Git(crate::GitError::Git {
                        args: format!("remove {}", worktree_path.display()),
                        stderr: format!(
                            "session registration failed: {error}; rollback failed: {removal_error}; retained worktree and branch {branch} for inspection"
                        ),
                    }));
                }
                if !path_is_explicitly_absent(&worktree_path) {
                    return Err(BrokerOpError::Git(crate::GitError::Git {
                        args: format!("remove {}", worktree_path.display()),
                        stderr: format!(
                            "session registration failed: {error}; Git reported removal but the path is not positively absent; retained worktree and branch {branch} for inspection"
                        ),
                    }));
                }
                if let Err(branch_error) = self.repo.delete_branch_ref_checked(&branch, &base) {
                    return Err(BrokerOpError::Git(crate::GitError::Git {
                        args: format!("delete refs/heads/{branch}"),
                        stderr: format!(
                            "session registration failed: {error}; worktree was removed, but branch rollback could not be confirmed: {branch_error}"
                        ),
                    }));
                }
                return Err(error.into());
            }
        };
        // The row now protects the checkout; the narrow claim is done.
        reservation.release();
        record_workspace_create_event(
            &mut self.store,
            &self.main_root,
            &worktree,
            session.id,
            &base,
            phase_timings_ms
                .get("git_worktree_add")
                .copied()
                .unwrap_or_default(),
        );
        self.store.set_session_foreign_files(session.id, &[])?;
        let planned_explicit_leases = self.planned_explicit_leases(session.id, &planned_paths)?;
        phase_timings_ms.insert(
            "session_registration".into(),
            u64::try_from(metadata_started.elapsed().as_millis()).unwrap_or(u64::MAX),
        );
        let preparation = timed_start_phase(&mut phase_timings_ms, "preparation_status", || {
            self.preparation_status(session.id)
        })?;
        let lease_overlaps = timed_start_phase(&mut phase_timings_ms, "lease_overlaps", || {
            Ok::<_, BrokerOpError>(self.planned_lease_overlaps(session.id, &planned_paths))
        })?;
        Ok(TimedStartReport {
            phase_timings_ms,
            report: StartReport {
                session,
                start_base,
                worktree_placement,
                planned_explicit_leases,
                lease_overlaps,
                preparation,
            },
        })
    }
}
