//! Polling due repository watches.

use super::*;

impl Broker {
    /// Poll every due, active repository watch once.
    ///
    /// Each new event is stored exactly once per (watch, PR, kind) and queued
    /// for every active subscription of the watch. A provider failure is
    /// recorded on the watch and retried later; it never fails the tick.
    pub fn tick_repository_watches(
        &mut self,
        provider: &dyn RepositoryWatchProvider,
        pr_provider: &dyn PullRequestWatchProvider,
        now_ms: i64,
        limit: usize,
    ) -> Result<RepositoryWatchTickReport, BrokerOpError> {
        let mut due: Vec<RepositoryWatch> = self
            .repository_watches(false)?
            .into_iter()
            .filter(|watch| watch.status == RepositoryWatchStatus::Active)
            .filter(|watch| watch.next_poll_at.is_none_or(|due| due <= now_ms))
            .collect();
        // Previously deferred listings precede watches just polled; a fixed
        // listing prefix must not starve later repositories indefinitely.
        due.sort_by_key(|watch| (watch.next_poll_at, watch.id));
        due.truncate(limit.max(1));
        let mut report = RepositoryWatchTickReport {
            deferred_watch_count: 0,
            schema_version: REPOSITORY_WATCH_SCHEMA_VERSION,
            tick_at: now_ms,
            due_watch_count: due.len(),
            polled_watch_count: 0,
            failed_watch_count: 0,
            event_count: 0,
            results: Vec::new(),
        };
        for watch in due {
            let result = self.poll_repository_watch_once(&watch, provider, pr_provider, now_ms)?;
            if result.budget_deferred {
                report.deferred_watch_count += 1;
            }
            if result.error_code.is_some() {
                report.failed_watch_count += 1;
            } else if !result.budget_deferred {
                report.polled_watch_count += 1;
            }
            report.event_count += result.events.len();
            report.results.push(result);
        }
        Ok(report)
    }

    fn poll_repository_watch_once(
        &mut self,
        watch: &RepositoryWatch,
        provider: &dyn RepositoryWatchProvider,
        pr_provider: &dyn PullRequestWatchProvider,
        now_ms: i64,
    ) -> Result<RepositoryWatchPollResult, BrokerOpError> {
        let mut result = RepositoryWatchPollResult {
            budget_deferred: false,
            watch_id: watch.id,
            display_repository: watch.display_repository.clone(),
            open_pull_requests: 0,
            events: Vec::new(),
            auto_watched: Vec::new(),
            error_code: None,
        };
        let owner_closed = self.store().session(watch.session_id)?.status.is_closed();
        if owner_closed {
            let tx = self
                .store()
                .connection_mut()
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "UPDATE repository_watches SET status = 'paused', last_error_code = ?3, updated_at = ?2 WHERE id = ?1",
                params![watch.id, now_ms, crate::outbox::OWNER_SESSION_CLOSED],
            )?;
            crate::outbox::retire_closed_session_deliveries(
                &tx,
                crate::outbox::OutboxTable::Repository,
                now_ms,
            )?;
            tx.commit()?;
            result.error_code = Some(crate::outbox::OWNER_SESSION_CLOSED.into());
            return Ok(result);
        }
        let next = now_ms + watch.poll_interval_seconds as i64 * 1_000;
        let open = match provider.list_open(&watch.display_repository, REPOSITORY_WATCH_LIST_LIMIT)
        {
            Ok(open) => open,
            Err(PullRequestWatchError::TickBudgetExhausted) => {
                result.budget_deferred = true;
                return Ok(result);
            }
            Err(error) => {
                let code = match error {
                    PullRequestWatchError::Provider(detail)
                        if detail.to_ascii_lowercase().contains("rate limit") =>
                    {
                        "rate_limited"
                    }
                    PullRequestWatchError::Spawn(_) => "provider_unavailable",
                    PullRequestWatchError::Json(_) => "invalid_provider_payload",
                    _ => "provider_error",
                };
                self.store().connection().execute(
                    "UPDATE repository_watches SET last_error_code = ?2, last_polled_at = ?3, next_poll_at = ?4, updated_at = ?3 WHERE id = ?1",
                    params![watch.id, code, now_ms, now_ms + 300_000],
                )?;
                result.error_code = Some(code.into());
                return Ok(result);
            }
        };
        result.open_pull_requests = open.len();
        let complete = open.len() < REPOSITORY_WATCH_LIST_LIMIT;
        let previous = self.repository_watch_seen(watch.id)?;
        let planned = plan_repository_events(watch, &previous, &open);

        let conn = self.store().connection_mut();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for pr in &open {
            tx.execute(
                "INSERT INTO repository_watch_pull_requests
                     (watch_id, pr_number, is_open, is_draft, first_seen_at, last_seen_at)
                 VALUES (?1, ?2, 1, ?3, ?4, ?4)
                 ON CONFLICT(watch_id, pr_number) DO UPDATE SET
                     is_open = 1, is_draft = excluded.is_draft, last_seen_at = excluded.last_seen_at",
                params![watch.id, pr.number, pr.is_draft, now_ms],
            )?;
        }
        if complete {
            let open_numbers: BTreeSet<i64> = open.iter().map(|pr| pr.number).collect();
            for (number, was_open, _) in &previous {
                if *was_open && !open_numbers.contains(number) {
                    tx.execute(
                        "UPDATE repository_watch_pull_requests SET is_open = 0, last_seen_at = ?3
                         WHERE watch_id = ?1 AND pr_number = ?2",
                        params![watch.id, number, now_ms],
                    )?;
                }
            }
        }
        let mut stored = Vec::new();
        for (pr, kind) in &planned {
            let inserted = tx.execute(
                "INSERT OR IGNORE INTO repository_watch_events
                     (watch_id, pr_number, kind, title, author, url, head_sha, is_draft, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    watch.id,
                    pr.number,
                    kind.as_str(),
                    pr.title,
                    pr.author,
                    pr.url,
                    pr.head_sha,
                    pr.is_draft,
                    now_ms,
                ],
            )?;
            if inserted == 0 {
                continue;
            }
            let event_id = tx.last_insert_rowid();
            tx.execute(
                "INSERT OR IGNORE INTO repository_delivery_outbox
                     (subscription_id, event_id, status, created_at, updated_at)
                 SELECT id, ?2, 'pending', ?3, ?3
                 FROM repository_delivery_subscriptions
                 WHERE watch_id = ?1 AND active = 1",
                params![watch.id, event_id, now_ms],
            )?;
            crate::store::insert_event(
                &tx,
                now_ms,
                "watch.repository.event",
                Some(watch.session_id),
                Some(
                    &serde_json::json!({
                        "repository_watch_id": watch.id,
                        "event_id": event_id,
                        "pr_number": pr.number,
                        "kind": kind.as_str(),
                    })
                    .to_string(),
                ),
            )?;
            stored.push(RepositoryWatchEvent {
                id: event_id,
                watch_id: watch.id,
                pr_number: pr.number,
                kind: *kind,
                title: pr.title.clone(),
                author: pr.author.clone(),
                url: pr.url.clone(),
                head_sha: pr.head_sha.clone(),
                is_draft: pr.is_draft,
                created_at: now_ms,
            });
        }
        tx.execute(
            "UPDATE repository_watches
             SET last_polled_at = ?2, next_poll_at = ?3, last_error_code = NULL, updated_at = ?2
             WHERE id = ?1",
            params![watch.id, now_ms, next],
        )?;
        tx.commit()?;

        if watch.auto_watch {
            // Recorded events are durable initialization intents. A failed
            // provider call must not lose that intent merely because the next
            // complete listing has no new event. Only consider currently open
            // PRs; a baseline entry without a subscribed event is not an intent.
            let mut considered = BTreeSet::new();
            for pr in &open {
                if !considered.insert(pr.number) {
                    continue;
                }
                let pending: bool = self.store_ref().connection().query_row(
                    "SELECT EXISTS(
                         SELECT 1 FROM repository_watch_events
                         WHERE watch_id = ?1 AND pr_number = ?2
                     ) AND NOT EXISTS(
                         SELECT 1 FROM pull_request_watches
                         WHERE session_id = ?3 AND canonical_repository = ?4
                             AND pr_number = ?2
                     )",
                    params![
                        watch.id,
                        pr.number,
                        watch.session_id,
                        watch.canonical_repository
                    ],
                    |row| row.get(0),
                )?;
                if !pending
                    || self
                        .store_ref()
                        .live_pull_request_watch_for_identity(
                            &watch.canonical_repository,
                            pr.number,
                        )?
                        .is_some()
                {
                    continue;
                }
                match self.start_pull_request_watch(
                    watch.session_id,
                    &watch.display_repository,
                    pr.number,
                    vec![
                        PullRequestActivityKind::Comment,
                        PullRequestActivityKind::Review,
                        PullRequestActivityKind::Check,
                    ],
                    watch.poll_interval_seconds,
                    pr_provider,
                    now_ms,
                ) {
                    Ok(created) => result.auto_watched.push(created.id),
                    Err(BrokerOpError::PullRequestWatch(
                        PullRequestWatchError::TickBudgetExhausted,
                    )) => {
                        // Events and outbox entries were committed before
                        // initialization. Leave that durable intent for retry.
                        result.budget_deferred = true;
                        break;
                    }
                    // Preserve the event and retry at the next due repository
                    // poll. Store only a safe code, never provider stderr.
                    Err(_) => result.error_code = Some("auto_watch_start_failed".into()),
                }
            }
            if let Some(code) = &result.error_code {
                self.store_ref().connection().execute(
                    "UPDATE repository_watches SET last_error_code = ?2 WHERE id = ?1",
                    params![watch.id, code],
                )?;
            }
        }
        result.events = stored;
        Ok(result)
    }

    fn repository_watch_seen(&self, watch_id: i64) -> Result<Vec<(i64, bool, bool)>, BrokerError> {
        let conn = self.store_ref().connection();
        let mut statement = conn.prepare(
            "SELECT pr_number, is_open, is_draft FROM repository_watch_pull_requests
             WHERE watch_id = ?1 ORDER BY pr_number",
        )?;
        let rows = statement.query_map([watch_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, bool>(2)?,
            ))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn repository_watch_events(
        &self,
        watch_id: i64,
    ) -> Result<Vec<RepositoryWatchEvent>, BrokerOpError> {
        let conn = self.store_ref().connection();
        let mut statement = conn.prepare(
            "SELECT id, watch_id, pr_number, kind, title, author, url, head_sha, is_draft, created_at
             FROM repository_watch_events WHERE watch_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([watch_id], repository_event_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }
}
