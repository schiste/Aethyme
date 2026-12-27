//! Planning a session push without running it.

use super::*;

impl Broker {
    /// Describe what [`Self::push_session`] would do without pushing: the
    /// same preflight and the same decision, against the remote branch read
    /// now. A push that would refuse is reported as `would_refuse` with the
    /// refusal; other failures (an unknown session, an unreadable store) are
    /// errors.
    pub fn plan_session_push(&mut self, session_id: i64) -> Result<SessionPushPlan, BrokerOpError> {
        let session = self.store_ref().session(session_id)?;
        let branch_ref = format!("refs/heads/{}", session.branch);
        let mut plan = SessionPushPlan {
            session_id,
            branch: session.branch.clone(),
            remote: String::new(),
            destination_ref: branch_ref.clone(),
            proposed_sha: None,
            remote_sha_last_known: None,
            remote_sha_recorded: None,
            remote_sha_tracking: None,
            remote_sha_observed: None,
            remote_observed: false,
            remote_read_error: None,
            mode: "would_refuse",
            lease_expected_sha: None,
            refusal: None,
            commits_to_push: None,
            pushed: false,
            command: format!("aethyme broker push --session {session_id}"),
        };
        match self.fill_push_plan(&session, &mut plan) {
            Ok(()) => Ok(plan),
            Err(BrokerOpError::SessionPushRefused { reason }) => {
                plan.mode = "would_refuse";
                plan.lease_expected_sha = None;
                plan.refusal = Some(reason);
                Ok(plan)
            }
            Err(error @ BrokerOpError::ClosedSessionOperation { .. })
            | Err(error @ BrokerOpError::SessionBranchMissing { .. }) => {
                plan.mode = "would_refuse";
                plan.refusal = Some(error.to_string());
                Ok(plan)
            }
            Err(error) => Err(error),
        }
    }

    /// The preflight of [`Self::push_session_attempt`], recorded into `plan`.
    fn fill_push_plan(
        &mut self,
        session: &crate::Session,
        plan: &mut SessionPushPlan,
    ) -> Result<(), BrokerOpError> {
        let session_id = session.id;
        if session.status.is_closed() {
            return Err(BrokerOpError::ClosedSessionOperation {
                session_id,
                repository_root: self.main_root().display().to_string(),
            });
        }
        if !Path::new(&session.worktree_path).is_dir() {
            return Err(refused(format!(
                "session {session_id} worktree is missing; broker push needs the session checkout to run its pre-push hook"
            )));
        }
        let repo = self.repo_handle();
        let default = tracked_default(repo).ok_or_else(|| {
            refused(
                "the main checkout's branch has no fetched upstream, so there is no trusted \
                 default branch to read the push policy from; set one with \
                 `git branch --set-upstream-to <remote>/<branch>`",
            )
        })?;
        plan.remote = default.remote.clone();
        let branch_ref = plan.destination_ref.clone();
        let head =
            repo.resolve_ref(&branch_ref)
                .ok_or_else(|| BrokerOpError::SessionBranchMissing {
                    session_id,
                    branch: session.branch.clone(),
                })?;
        plan.proposed_sha = Some(head.clone());
        let tracking = repo.resolve_ref(&format!(
            "refs/remotes/{}/{}",
            default.remote, session.branch
        ));
        plan.remote_sha_tracking = tracking.clone();
        plan.commits_to_push = repo
            .commits_not_on_remotes(&head)
            .ok()
            .map(|commits| u32::try_from(commits.len()).unwrap_or(u32::MAX));
        let recorded = self.store_ref().meta_get(&pushed_oid_key(session_id))?;
        plan.remote_sha_recorded = recorded.clone();
        let repo = self.repo_handle();
        plan.remote_sha_last_known =
            believed_remote_tip(repo, recorded.as_deref(), tracking.as_deref());
        if let Some(reason) = branch_refusal(&session.branch, &default.branch) {
            return Err(refused(reason));
        }
        if !push_authorized(repo, &default)? {
            return Err(refused(format!(
                "repository policy {SESSION_PUSH_POLICY_KEY} is not enabled on {} ({})",
                default.tracking_ref,
                &default.commit[..default.commit.len().min(12)],
            )));
        }
        let target = repo
            .resolve_remote_target(&default.remote, None)
            .map_err(|error| refused(format!("remote {:?}: {error}", default.remote)))?;
        // The read the push makes under its lock, made once here.
        let tip = match repo.remote_ref_oids(&default.remote, std::slice::from_ref(&branch_ref)) {
            Ok(tips) => {
                plan.remote_observed = true;
                let tip = tips.get(&branch_ref).cloned().flatten();
                plan.remote_sha_observed = tip.clone();
                tip
            }
            Err(error) => {
                // Decide against the belief, as the push does before its read.
                plan.remote_read_error = Some(error.to_string());
                plan.remote_sha_last_known.clone()
            }
        };
        if tip.as_deref() == Some(head.as_str()) {
            plan.mode = "up_to_date";
            return Ok(());
        }
        let path = self.push_path(
            session_id,
            &session.branch,
            &default.remote,
            &target.coordination_key,
            &head,
            recorded.as_deref(),
            tip.as_deref(),
        )?;
        match path.lease() {
            None => plan.mode = "fast_forward",
            Some(oid) => {
                plan.mode = "lease";
                plan.lease_expected_sha = Some(oid.to_string());
            }
        }
        Ok(())
    }
}
