//! Finding or opening the session's pull request.

use super::*;

impl Broker {
    /// Find the open pull request for the session branch, or create one in the
    /// trusted configured mode. Existing pull requests are never changed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_session_pull_request(
        &mut self,
        session: &crate::Session,
        default: &TrackedDefault,
        repository: &str,
        head: &str,
        open_as: SessionPullRequestOpenAs,
        stacked: Option<&crate::session_stack::StackedPullRequestBase>,
        cwd: &Path,
    ) -> Result<SessionPullRequest, BrokerOpError> {
        if let Some(existing) =
            self.find_session_pull_request(session.id, repository, &session.branch, cwd)?
        {
            return Ok(existing);
        }
        let compare_ref = stacked.map_or(default.tracking_ref.as_str(), |stacked| {
            stacked.compare_ref.as_str()
        });
        let commits = self.repo_handle().commits_between(compare_ref, head)?;
        let title = commits
            .last()
            .map(|commit| commit.subject.clone())
            .filter(|subject| !subject.trim().is_empty())
            .or_else(|| session.task.clone())
            .unwrap_or_else(|| session.branch.clone());
        let base = BaseBranchFiles::read(self.repo_handle(), &default.tracking_ref);
        let messages: Vec<String> = commits
            .iter()
            .rev()
            .map(|commit| {
                self.repo_handle()
                    .commit_message(&commit.sha)
                    .unwrap_or_else(|_| commit.subject.clone())
            })
            .collect();
        let body_commits: Vec<crate::pr_body::BodyCommit<'_>> = commits
            .iter()
            .rev()
            .zip(&messages)
            .map(|(commit, message)| crate::pr_body::BodyCommit {
                sha: &commit.sha,
                subject: &commit.subject,
                message,
            })
            .collect();
        let body = crate::pr_body::compose(
            session.task.as_deref(),
            &body_commits,
            base.template.as_deref(),
        )
        .map_err(|error| refused(error.to_string()))?;
        let body = match stacked {
            Some(stacked) => {
                crate::session_stack::stacked_pull_request_body(&body, stacked, &default.branch)
            }
            None => body,
        };
        let audit = serde_json::json!({
            "train_id": null,
            "sessions": [session.id],
            "base_target_sha": default.commit.as_str(),
            "gate_run_id": null,
            "trace_ids": [format!("session-{}", session.id)],
        });
        let body = format!(
            "{body}\n\n<!-- aethyme-audit:v1 {} -->",
            serde_json::to_string(&audit).map_err(|error| refused(error.to_string()))?
        );
        let base_branch = stacked.map_or_else(
            || default.branch.clone(),
            |stacked| stacked.base_branch.clone(),
        );
        let mut args = vec!["pr".into(), "create".into()];
        if open_as == SessionPullRequestOpenAs::Draft {
            args.push("--draft".into());
        }
        args.extend([
            "--head".into(),
            session.branch.clone(),
            "--base".into(),
            base_branch,
            "--title".into(),
            title,
            "--body".into(),
            body,
        ]);
        let create = self.run_coordinated_operation_at_with_wait(
            CoordinatedCommand {
                session_id: session.id,
                provider: OperationProvider::Github,
                repository: Some(repository.to_string()),
                resolved_target: None,
                scope: Some(format!("session-push:pr-create:{}", session.branch)),
                declared_effect: Some(OperationEffect::Write),
                destructive_confirmed: false,
                // A stacked base is the parent session's own branch: name
                // that session so the coordinated write may attribute it.
                cross_session: stacked.and_then(|stacked| stacked.cross_session),
                ref_write_acknowledged: false,
                authorization_reason: Some(format!("repository policy {SESSION_PUSH_POLICY_KEY}")),
                args,
            },
            cwd,
            push_operation_wait(),
        )?;
        if !create.ok() {
            return Err(operation_failure("pull request creation", &create));
        }
        // The provider, not gh's output text, is the evidence the PR exists.
        let mut created = self
            .find_session_pull_request(session.id, repository, &session.branch, cwd)?
            .ok_or_else(|| BrokerOpError::SessionPushFailed {
                phase: "pull request lookup after creation",
                operation_id: create.operation.id,
                status: create.operation.status.as_str(),
                stderr: format!(
                    "gh reported success but lists no open pull request for {}",
                    session.branch
                ),
            })?;
        created.created = true;
        created.ci_skips_drafts = base.ci_skips_drafts;
        // This push opened the pull request, so its opening is known now, not
        // only once someone watches it — and PR monitoring is off by default,
        // so without this most pull requests would never get a lifetime in
        // `broker advanced insights`. Recorded after the provider confirmed the
        // pull request exists, so the instant is never before the real one; a
        // later watch poll that reads the provider's `createdAt` can only move
        // it earlier (milestones keep the earliest sighting). Best-effort: the
        // push already succeeded and must not fail over telemetry.
        crate::warn_unrecorded(
            "record when the pull request opened",
            self.store().record_pull_request_opened(
                repository,
                created.number,
                Some(session.id),
                crate::clock::epoch_ms(),
            ),
        );
        Ok(created)
    }

    /// The newest unmerged pull request the broker recorded for this session.
    pub(super) fn recorded_open_pull_request(
        &self,
        session_id: i64,
        repository: &str,
    ) -> Option<i64> {
        self.store_ref()
            .session_pull_request_merges(session_id)
            .ok()?
            .iter()
            .filter(|(recorded, _, merged)| {
                merged.is_none() && recorded.eq_ignore_ascii_case(repository)
            })
            .map(|(_, number, _)| *number)
            .max()
    }

    /// This repository's open pull request for `branch`, never a fork's with
    /// the same branch name. Fails when GitHub's answer does not settle it.
    pub(crate) fn find_session_pull_request(
        &mut self,
        session_id: i64,
        repository: &str,
        branch: &str,
        cwd: &Path,
    ) -> Result<Option<SessionPullRequest>, BrokerOpError> {
        let list = self.run_coordinated_operation_at_with_wait(
            CoordinatedCommand {
                session_id,
                provider: OperationProvider::Github,
                repository: Some(repository.to_string()),
                resolved_target: None,
                scope: Some(format!("session-push:pr-list:{branch}")),
                declared_effect: Some(OperationEffect::Read),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: None,
                args: vec![
                    "pr".into(),
                    "list".into(),
                    "--head".into(),
                    branch.to_string(),
                    "--state".into(),
                    "open".into(),
                    "--limit".into(),
                    PULL_REQUEST_LOOKUP_LIMIT.to_string(),
                    "--json".into(),
                    "number,url,state,headRefName,isDraft,isCrossRepository".into(),
                ],
            },
            cwd,
            push_operation_wait(),
        )?;
        if !list.ok() {
            return Err(operation_failure("pull request lookup", &list));
        }
        parse_complete_pull_request_list(&list.stdout, branch, list.stdout_truncated)
    }
}
