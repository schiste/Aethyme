//! One scheduler tick over the due watches.

use super::*;

impl Broker {
    /// Polls a bounded, deterministic prefix of watches which are due now.
    ///
    /// Provider failures are converted into persisted, bounded retry state so
    /// an external scheduler never needs to parse stderr or invent backoff.
    /// A rate-limit response defers the remainder of this tick without making
    /// additional provider calls.
    pub fn tick_pull_request_watches(
        &mut self,
        provider: &dyn PullRequestWatchProvider,
        now_ms: i64,
        limit: usize,
    ) -> Result<PullRequestSchedulerTickReport, BrokerOpError> {
        if !(1..=MAX_PR_SCHEDULER_LIMIT).contains(&limit) {
            return Err(PullRequestWatchError::Invalid(format!(
                "scheduler limit must be between 1 and {MAX_PR_SCHEDULER_LIMIT}"
            ))
            .into());
        }

        let mut due = self
            .pull_request_watches(false)?
            .into_iter()
            .filter(|watch| {
                watch.status == PullRequestWatchStatus::Active
                    && watch.next_poll_at.is_some_and(|due_at| due_at <= now_ms)
            })
            .collect::<Vec<_>>();
        due.sort_by(|left, right| {
            (
                left.next_poll_at,
                &left.canonical_repository,
                left.pr_number,
                left.id,
            )
                .cmp(&(
                    right.next_poll_at,
                    &right.canonical_repository,
                    right.pr_number,
                    right.id,
                ))
        });
        let due_watch_count = due.len();
        let mut results = Vec::new();
        let mut rate_limit_until = None;

        for watch in due.into_iter().take(limit) {
            let due_at = watch.next_poll_at.unwrap_or(now_ms);
            if let Some(retry_at) = rate_limit_until {
                let updated = self.store().record_pull_request_watch_failure(
                    watch.id,
                    "rate_limited_shared",
                    retry_at,
                    now_ms,
                    false,
                )?;
                results.push(PullRequestSchedulerWatchResult {
                    watch_id: watch.id,
                    canonical_repository: watch.canonical_repository,
                    pr_number: watch.pr_number,
                    due_at,
                    attempted: false,
                    disposition: PullRequestSchedulerDisposition::DeferredByRateLimit,
                    error_code: updated.last_error_code,
                    retry_at: updated.next_poll_at,
                    poll: None,
                });
                continue;
            }

            match self.poll_pull_request_watch(watch.id, provider, now_ms) {
                Ok(poll) => results.push(PullRequestSchedulerWatchResult {
                    watch_id: watch.id,
                    canonical_repository: watch.canonical_repository,
                    pr_number: watch.pr_number,
                    due_at,
                    attempted: true,
                    disposition: PullRequestSchedulerDisposition::Polled,
                    error_code: None,
                    retry_at: poll.watch.next_poll_at,
                    poll: Some(poll),
                }),
                Err(BrokerOpError::PullRequestWatch(
                    PullRequestWatchError::TickBudgetExhausted,
                )) => {
                    // No provider dispatch occurred. Preserve the due cursor and
                    // previous error verbatim so the next tick can resume.
                    results.push(PullRequestSchedulerWatchResult {
                        watch_id: watch.id,
                        canonical_repository: watch.canonical_repository,
                        pr_number: watch.pr_number,
                        due_at,
                        attempted: false,
                        disposition: PullRequestSchedulerDisposition::DeferredByBudget,
                        error_code: Some("tick_budget_exhausted".into()),
                        retry_at: watch.next_poll_at,
                        poll: None,
                    });
                }
                Err(BrokerOpError::PullRequestWatch(error)) => {
                    let (error_code, is_rate_limit, retry_at) =
                        scheduler_failure(&error, &watch, now_ms);
                    let current = self.pull_request_watch(watch.id)?;
                    let retry_at = if current.status == PullRequestWatchStatus::Active {
                        let updated = self.store().record_pull_request_watch_failure(
                            watch.id, error_code, retry_at, now_ms, true,
                        )?;
                        updated.next_poll_at
                    } else {
                        current.next_poll_at
                    };
                    if is_rate_limit {
                        rate_limit_until = retry_at;
                    }
                    results.push(PullRequestSchedulerWatchResult {
                        watch_id: watch.id,
                        canonical_repository: watch.canonical_repository,
                        pr_number: watch.pr_number,
                        due_at,
                        attempted: true,
                        disposition: PullRequestSchedulerDisposition::Failed,
                        error_code: Some(error_code.into()),
                        retry_at,
                        poll: None,
                    });
                }
                Err(error) => return Err(error),
            }
        }

        let next_tick_at = self
            .pull_request_watches(false)?
            .into_iter()
            .filter(|watch| watch.status == PullRequestWatchStatus::Active)
            .filter_map(|watch| watch.next_poll_at)
            .min();
        Ok(PullRequestSchedulerTickReport {
            schema_version: PULL_REQUEST_SCHEDULER_SCHEMA_VERSION,
            tick_at: now_ms,
            limit,
            due_watch_count,
            attempted_watch_count: results.iter().filter(|item| item.attempted).count(),
            successful_watch_count: results
                .iter()
                .filter(|item| item.disposition == PullRequestSchedulerDisposition::Polled)
                .count(),
            failed_watch_count: results
                .iter()
                .filter(|item| item.disposition == PullRequestSchedulerDisposition::Failed)
                .count(),
            deferred_watch_count: results
                .iter()
                .filter(|item| {
                    matches!(
                        item.disposition,
                        PullRequestSchedulerDisposition::DeferredByRateLimit
                            | PullRequestSchedulerDisposition::DeferredByBudget
                    )
                })
                .count(),
            rate_limit_until,
            next_tick_at,
            results,
        })
    }
}
