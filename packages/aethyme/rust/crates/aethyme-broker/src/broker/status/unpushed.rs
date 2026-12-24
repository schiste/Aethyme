//! The work of a session that no remote holds.

use super::*;

impl Broker {
    /// The commit publication actually targets, and a label naming it.
    ///
    /// `head_commit()` is whatever branch happens to be checked out, which is
    /// the default branch only by coincidence. Counting integration's lead
    /// against it reported "ahead of main by 382 commits" on a checkout sitting
    /// on an eleven-day-old feature branch, while the lead over the published
    /// branch was one commit -- and an agent refused to publish on that number.
    ///
    /// Preference order is what-is-published first: the remote-tracking default
    /// branch, then the local default branch, then the checkout. The last two
    /// keep a repository without a fetched remote working exactly as before,
    /// and the label says which one answered so the number is never read
    /// against the wrong baseline again.
    pub(in super::super) fn publication_baseline(&self) -> Result<(String, String), BrokerOpError> {
        let branch = self
            .repo
            .symbolic_ref("refs/remotes/origin/HEAD")
            .and_then(|head_ref| head_ref.rsplit('/').next().map(str::to_string));
        if let Some(branch) = branch.as_deref() {
            let remote_ref = format!("refs/remotes/origin/{branch}");
            if let Some(commit) = self.repo.resolve_ref(&remote_ref) {
                return Ok((remote_ref, commit));
            }
            let local_ref = format!("refs/heads/{branch}");
            if let Some(commit) = self.repo.resolve_ref(&local_ref) {
                return Ok((local_ref, commit));
            }
        }
        Ok(("HEAD".to_string(), self.repo.head_commit()?))
    }

    /// Unpushed work across live sessions and the integration branch.
    ///
    /// Empty when the repository has no remote: there is nowhere to push to,
    /// so every commit would count and the number would mean nothing.
    pub fn unpushed_work(&self, now_ms: i64) -> Result<crate::UnpushedWorkReport, BrokerOpError> {
        self.unpushed_work_within(now_ms, None)
    }

    /// [`Self::unpushed_work`], reading session checkouts in parallel and
    /// listing in `not_inspected_sessions` every session not reached before
    /// `deadline` (#460). One cherry-marked `rev-list` per session against an
    /// upstream that moved far ahead is what kept `doctor` running for half a
    /// minute on a repository with seventy sessions.
    pub fn unpushed_work_within(
        &self,
        now_ms: i64,
        deadline: Option<std::time::Instant>,
    ) -> Result<crate::UnpushedWorkReport, BrokerOpError> {
        let push_session_branches = crate::session_push::session_push_enabled(&self.repo);
        let mut report = crate::UnpushedWorkReport {
            push_session_branches,
            ..Default::default()
        };
        let sessions = self.store.live_sessions()?;
        if self.repo.remotes()?.is_empty() {
            return Ok(report);
        }
        let (baseline_ref, _) = self.publication_baseline()?;
        let upstream = baseline_ref
            .starts_with("refs/remotes/")
            .then_some(baseline_ref.as_str());
        let integration_fallback = Some(self.integration_head_snapshot()?.1);
        let inspected = crate::worktree_report::inspect_in_parallel(&sessions, |session| {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                return Err(());
            }
            session_off_remote_work(session, upstream, integration_fallback.as_deref())
                .map_err(|_| ())
        });
        for (session, inspected) in sessions.into_iter().zip(inspected) {
            let Ok(found) = inspected else {
                report.not_inspected_sessions.push(session.id);
                continue;
            };
            let Some((head, work)) = found else {
                continue;
            };
            if work.commits == 0 {
                continue;
            }
            let age = now_ms.saturating_sub(work.oldest_at_ms.unwrap_or(now_ms));
            report.sessions.push(crate::UnpushedSessionWork {
                session_id: session.id,
                branch: session.branch.clone(),
                head,
                unpushed_commits: work.commits,
                oldest_unpushed_at_ms: work.oldest_at_ms,
                severity: crate::unpushed::session_severity(age, push_session_branches),
                command: format!("aethyme broker push --session {}", session.id),
            });
        }
        if let Some(upstream) = upstream {
            let (branch, head) = self.integration_head_snapshot()?;
            let unpublished = self
                .repo
                .cherry_marked(upstream, &head, crate::CherrySide::Right)?;
            let off_remote =
                crate::unpushed::off_remote_work(&self.repo, &head, &[], Some(upstream))?;
            let pending = unpublished
                .iter()
                .filter(|(_, equivalent)| !equivalent)
                .map(|(commit, _)| commit.as_str())
                .collect::<Vec<_>>();
            if !pending.is_empty() {
                let oldest = self.repo.oldest_commit_time_ms(&pending);
                let age = now_ms.saturating_sub(oldest.unwrap_or(now_ms));
                report.integration = Some(crate::UnpublishedIntegrationWork {
                    branch,
                    head,
                    upstream_ref: upstream.to_string(),
                    unpublished_commits: u32::try_from(pending.len()).unwrap_or(u32::MAX),
                    on_no_remote: off_remote.commits,
                    oldest_unpublished_at_ms: oldest,
                    severity: crate::unpushed::integration_severity(age),
                });
            }
        }
        Ok(report)
    }

    pub(crate) fn default_branch_tip(&self) -> Result<(String, String, String), BrokerOpError> {
        let repo = self.repo_handle();
        let head_ref = repo.symbolic_ref("refs/remotes/origin/HEAD").ok_or_else(|| {
            BrokerOpError::MainReconcileUnavailable {
                reason: "refs/remotes/origin/HEAD is unset, so the default branch is unknown; set it with `git remote set-head origin --auto`".into(),
            }
        })?;
        let branch = head_ref
            .rsplit('/')
            .next()
            .ok_or_else(|| BrokerOpError::MainReconcileUnavailable {
                reason: format!("cannot read a branch name from {head_ref}"),
            })?
            .to_string();
        let local_ref = format!("refs/heads/{branch}");
        let local_sha = repo.resolve_ref(&local_ref).ok_or_else(|| {
            BrokerOpError::MainReconcileUnavailable {
                reason: format!("{local_ref} does not resolve"),
            }
        })?;
        Ok((branch, local_ref, local_sha))
    }
}
