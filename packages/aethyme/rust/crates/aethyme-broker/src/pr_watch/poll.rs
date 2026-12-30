//! Polling one watch.

use super::*;

impl Broker {
    pub fn poll_pull_request_watch(
        &mut self,
        id: i64,
        provider: &dyn PullRequestWatchProvider,
        now_ms: i64,
    ) -> Result<PullRequestWatchPollReport, BrokerOpError> {
        let current = self.pull_request_watch(id)?;
        if current.status != PullRequestWatchStatus::Active {
            return Err(PullRequestWatchError::Invalid(format!(
                "watch {id} is {}; only active watches can be polled",
                current.status.as_str()
            ))
            .into());
        }
        let owner = self.store().session(current.session_id)?;
        if owner.status.is_closed() {
            self.store().update_pull_request_watch_status(
                id,
                PullRequestWatchStatus::Paused,
                now_ms,
                Some(crate::outbox::OWNER_SESSION_CLOSED),
            )?;
            crate::outbox::retire_closed_session_deliveries(
                self.store().connection(),
                crate::outbox::OutboxTable::PullRequest,
                now_ms,
            )?;
            return Err(PullRequestWatchError::Invalid(format!(
                "owner session {} is closed; watch {id} was paused",
                current.session_id
            ))
            .into());
        }
        let snapshot = provider.inspect(&PullRequestWatchRequest {
            repository: current.display_repository.clone(),
            pr_number: current.pr_number,
            event_kinds: current.event_kinds.clone(),
        })?;
        let digest = activity_digest(&snapshot);
        let status = if snapshot.state == "open" {
            PullRequestWatchStatus::Active
        } else {
            PullRequestWatchStatus::Completed
        };
        let result = self
            .store()
            .record_pull_request_watch_poll(id, &snapshot, &digest, status, now_ms)?;
        // The watched pull request merged or closed: sessions stacked on its
        // session are retargeted or told. Best-effort, after the poll is
        // recorded; nothing is read when no session is stacked on it.
        if status == PullRequestWatchStatus::Completed {
            for failure in self.reconcile_stack_children(
                current.session_id,
                &crate::session_stack::GhCliPullRequestReader,
            ) {
                eprintln!("warning: aethyme could not update a stacked session: {failure}");
            }
        }
        Ok(PullRequestWatchPollReport {
            changed: digest != current.cursor_digest,
            activity_count: snapshot.activities.len(),
            new_activity_count: result
                .batch
                .as_ref()
                .map_or(0, |batch| batch.activities.len()),
            batch: result.batch,
            previous_cursor_digest: current.cursor_digest,
            observed_cursor_digest: digest,
            pr_url: snapshot.url,
            watch: result.watch,
        })
    }
}

pub(super) fn scheduler_failure(
    error: &PullRequestWatchError,
    watch: &PullRequestWatch,
    now_ms: i64,
) -> (&'static str, bool, i64) {
    let base_seconds = watch.poll_interval_seconds.max(15);
    let (code, rate_limited, retry_seconds) = match error {
        PullRequestWatchError::TickBudgetExhausted => {
            unreachable!("handled before failure recording")
        }
        PullRequestWatchError::Spawn(_) => ("provider_unavailable", false, base_seconds * 2),
        PullRequestWatchError::Json(_) => ("invalid_provider_payload", false, 300),
        PullRequestWatchError::Invalid(_) | PullRequestWatchError::NotFound(_) => {
            ("watch_invalid", false, 300)
        }
        PullRequestWatchError::Provider(detail) => {
            let detail = detail.to_ascii_lowercase();
            if detail.contains("rate limit") || detail.contains("secondary rate") {
                ("rate_limited", true, 900)
            } else if detail.contains("auth")
                || detail.contains("login")
                || detail.contains("credential")
                || detail.contains("http 401")
                || detail.contains("http 403")
            {
                ("authentication_failed", false, 300)
            } else {
                ("provider_error", false, base_seconds * 2)
            }
        }
    };
    (
        code,
        rate_limited,
        now_ms + retry_seconds.clamp(30, 900) as i64 * 1_000,
    )
}
