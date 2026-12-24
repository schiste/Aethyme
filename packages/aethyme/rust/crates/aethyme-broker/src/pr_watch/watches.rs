//! Creating and reading watches.

use super::*;

impl Broker {
    /// Automatic association never resets an existing cursor or paused choice.
    pub(crate) fn ensure_session_pull_request_watch(
        &mut self,
        session_id: i64,
        repository: &str,
        pr_number: i64,
        provider: &dyn PullRequestWatchProvider,
        now_ms: i64,
    ) -> Result<i64, BrokerOpError> {
        let target = resolve_github_target(repository, &[])?;
        if let Some(existing) = self
            .store_ref()
            .live_pull_request_watch_for_identity(&target.coordination_key, pr_number)?
        {
            if existing.session_id != session_id {
                return Err(PullRequestWatchError::Invalid(format!(
                    "PR #{pr_number} is already watched by session {}",
                    existing.session_id
                ))
                .into());
            }
            return Ok(existing.id);
        }
        self.start_pull_request_watch(
            session_id,
            repository,
            pr_number,
            vec![
                PullRequestActivityKind::Comment,
                PullRequestActivityKind::Review,
                PullRequestActivityKind::Check,
            ],
            DEFAULT_PR_WATCH_INTERVAL_SECONDS,
            provider,
            now_ms,
        )
        .map(|watch| watch.id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_pull_request_watch(
        &mut self,
        session_id: i64,
        repository: &str,
        pr_number: i64,
        event_kinds: Vec<PullRequestActivityKind>,
        poll_interval_seconds: u64,
        provider: &dyn PullRequestWatchProvider,
        now_ms: i64,
    ) -> Result<PullRequestWatch, BrokerOpError> {
        let session = self.store().session(session_id)?;
        if session.status.is_closed() {
            return Err(
                PullRequestWatchError::Invalid(format!("session {session_id} is closed")).into(),
            );
        }
        validate_watch_input(pr_number, &event_kinds, poll_interval_seconds)?;
        let target = resolve_github_target(repository, &[])?;
        let request = PullRequestWatchRequest {
            repository: target.display_slug.clone(),
            pr_number,
            event_kinds: normalize_event_kinds(event_kinds),
        };
        let snapshot = provider.inspect(&request)?;
        if snapshot.number != pr_number || snapshot.state != "open" {
            return Err(PullRequestWatchError::Invalid(format!(
                "PR #{pr_number} must exist and be open"
            ))
            .into());
        }
        let cursor_digest = activity_digest(&snapshot);
        let watch = self
            .store()
            .insert_pull_request_watch(&NewPullRequestWatch {
                session_id,
                provider: "github".into(),
                canonical_repository: target.coordination_key,
                display_repository: target.display_slug,
                pr_number,
                target_branch: snapshot.target_branch,
                head_sha: snapshot.head_sha,
                is_draft: snapshot.is_draft,
                event_kinds: request.event_kinds,
                poll_interval_seconds,
                cursor_digest,
                baseline_activities: snapshot.activities,
                now_ms,
            })?;
        Ok(watch)
    }

    pub fn pull_request_watches(
        &self,
        include_terminal: bool,
    ) -> Result<Vec<PullRequestWatch>, BrokerOpError> {
        Ok(self.store_ref().pull_request_watches(include_terminal)?)
    }

    pub fn pull_request_watch(&self, id: i64) -> Result<PullRequestWatch, BrokerOpError> {
        self.store_ref()
            .pull_request_watch(id)?
            .ok_or_else(|| PullRequestWatchError::NotFound(id).into())
    }
}
