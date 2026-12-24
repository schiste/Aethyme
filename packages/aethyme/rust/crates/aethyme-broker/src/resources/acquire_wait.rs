//! Waiting in the queue for capacity.

use super::*;

impl HostResourceCoordinator {
    /// Wait in arrival order. The first contended attempt records a durable
    /// waiter row; the row is removed on grant, on a refusal waiting cannot
    /// resolve, on timeout, and (by any other acquirer) once this process is
    /// gone or its deadline or heartbeat has lapsed.
    ///
    /// Between attempts this sleeps in short ticks and reads only
    /// `PRAGMA data_version`, which changes when another connection commits.
    /// The head of a queue retries on the first change and at least every
    /// second; waiters behind it retry at most once a second on a change and
    /// back off to five seconds without one.
    pub(super) fn acquire_with_wait_inner<F>(
        &mut self,
        request: &HostResourceRequest,
        wait: std::time::Duration,
        supervised: bool,
        mut on_conflict: F,
    ) -> Result<HostResourceGrant, HostResourceError>
    where
        F: FnMut(&str, &HostResourceQueueReport),
    {
        self.acquire_with_wait_clocked(
            request,
            wait,
            supervised,
            |message, queue| {
                on_conflict(message, queue);
                Ok(())
            },
            &mut now_ms,
        )
    }

    /// The waiting loop with an injectable wall clock. The wait deadline and
    /// the waiter row's `deadline_at` come from the same clock, so a process
    /// that was suspended past its deadline (a sleeping laptop stops the
    /// monotonic clock, not the wall clock) ends its wait instead of writing
    /// a row that is already dead.
    pub(super) fn acquire_with_wait_clocked<F>(
        &mut self,
        request: &HostResourceRequest,
        wait: std::time::Duration,
        supervised: bool,
        mut on_conflict: F,
        clock: &mut dyn FnMut() -> i64,
    ) -> Result<HostResourceGrant, HostResourceError>
    where
        F: FnMut(&str, &HostResourceQueueReport) -> Result<(), HostResourceError>,
    {
        let started_at = clock();
        let deadline_at =
            started_at.saturating_add(i64::try_from(wait.as_millis()).unwrap_or(i64::MAX));
        let pid = i64::from(std::process::id());
        let mut stats = HostResourceWaitStats::default();
        let mut ticket = None;
        let mut enqueued_at = None;
        let mut tail_gap = wait_queue::TAIL_POLL_MIN;
        let mut last_position = None;
        let result = loop {
            let now = clock();
            let registration = (now < deadline_at).then_some(wait_queue::WaitRegistration {
                pid,
                deadline_at,
                ticket,
                enqueued_at,
            });
            stats.attempts = stats.attempts.saturating_add(1);
            let attempt =
                match self.acquire_attempt(request, supervised, registration.as_ref(), now) {
                    Ok(attempt) => attempt,
                    // An immediate transaction may lose the writer race, including
                    // when settling a waiter. Retry only after SQLite has left
                    // the transaction, before the caller's original deadline.
                    Err(HostResourceError::Sqlite(error))
                        if registration.is_some()
                            && self.conn.is_autocommit()
                            && error.sqlite_error_code()
                                == Some(rusqlite::ErrorCode::DatabaseBusy) =>
                    {
                        let remaining = deadline_at.saturating_sub(clock());
                        if remaining <= 0 {
                            break Err(error.into());
                        }
                        let _retry = crate::phase_telemetry::span("resource_wait_db_backoff");
                        std::thread::sleep(
                            wait_queue::POLL_TICK
                                .min(std::time::Duration::from_millis(remaining as u64)),
                        );
                        stats.poll_ticks = stats.poll_ticks.saturating_add(1);
                        if clock() >= deadline_at {
                            break Err(error.into());
                        }
                        continue;
                    }
                    Err(error) => break Err(error),
                };
            stats.reaped_dead_waiters = stats.reaped_dead_waiters.saturating_add(attempt.reaped);
            let queue = attempt.queue;
            if queue.queued {
                stats.queued = true;
                stats.times_skipped = queue.times_skipped;
                if ticket.is_none() {
                    ticket = attempt.ticket;
                    enqueued_at = queue.enqueued_at;
                    stats.position_at_enqueue = Some(queue.position);
                }
            }
            let conflict = match attempt.result {
                Ok(grant) => {
                    stats.times_skipped = stats.times_skipped.max(attempt.times_skipped);
                    stats.final_queue = Some(queue);
                    break Ok(grant);
                }
                Err(conflict) => conflict,
            };
            if conflict.code != "resource_contention" || clock() >= deadline_at {
                stats.final_queue = Some(queue);
                break Err(conflict.into());
            }
            // The attempt has ended its transaction. A callback can use a
            // different connection to the same host database here.
            if let Err(error) = on_conflict(&conflict.message, &queue) {
                break Err(error);
            }
            let head = queue.position == 0;
            if last_position.is_some_and(|last| queue.position < last) {
                tail_gap = wait_queue::TAIL_POLL_MIN;
            }
            last_position = Some(queue.position);
            let (min_gap, max_gap) = if head {
                (wait_queue::POLL_TICK, wait_queue::HEAD_POLL_MAX)
            } else {
                let gap = tail_gap;
                tail_gap = (tail_gap * 2).min(wait_queue::TAIL_POLL_MAX);
                (wait_queue::TAIL_POLL_MIN, gap)
            };
            let attempted = std::time::Instant::now();
            // A failed read only loses the early wake-up; the bounded retry
            // interval still applies.
            let version = self.data_version().ok();
            loop {
                let remaining_ms = deadline_at.saturating_sub(clock());
                if remaining_ms <= 0 {
                    break;
                }
                let remaining = std::time::Duration::from_millis(remaining_ms as u64);
                std::thread::sleep(remaining.min(wait_queue::POLL_TICK));
                stats.poll_ticks = stats.poll_ticks.saturating_add(1);
                let elapsed = attempted.elapsed();
                if elapsed >= max_gap {
                    break;
                }
                if elapsed >= min_gap && version.is_some() && self.data_version().ok() != version {
                    break;
                }
            }
        };
        if result.is_err() && stats.queued {
            // Leave no record behind. Should this fail, the row stops gating
            // anyone at its deadline and is reaped by the next acquirer.
            crate::warn_unrecorded(
                "withdraw the host resource waiter record",
                self.withdraw_waiter(&request.request_id, pid),
            );
        }
        stats.waited_ms = u64::try_from(clock().saturating_sub(started_at)).unwrap_or(0);
        self.last_wait = Some(stats);
        result
    }

    fn data_version(&self) -> Result<i64, HostResourceError> {
        Ok(self
            .conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))?)
    }
}
