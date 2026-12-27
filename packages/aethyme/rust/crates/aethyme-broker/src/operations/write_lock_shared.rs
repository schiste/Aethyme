//! Shared and recorded holds of the write lock.

use super::*;

impl RepositoryWriteLock {
    /// Scoped Git writers share the historical repository lock before taking
    /// their exact resource lock. A legacy or wide exclusive writer therefore
    /// still excludes every scoped writer; different resources may coexist.
    pub(super) fn acquire_shared(
        main_root: &Path,
        repository: &str,
        owner: (i64, Option<i64>),
        describe_holder: impl FnMut() -> Result<String, BrokerOpError>,
        queue_wait: QueueWait,
        report_progress: impl FnMut(&str, Duration),
    ) -> Result<Self, BrokerOpError> {
        Self::acquire_mode(
            main_root,
            repository,
            owner,
            describe_holder,
            queue_wait,
            OPERATION_LOCK_PROGRESS_INTERVAL,
            report_progress,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn acquire_mode(
        main_root: &Path,
        repository: &str,
        (operation_id, session_id): (i64, Option<i64>),
        mut describe_holder: impl FnMut() -> Result<String, BrokerOpError>,
        queue_wait: QueueWait,
        progress_interval: Duration,
        mut report_progress: impl FnMut(&str, Duration),
        shared: bool,
    ) -> Result<Self, BrokerOpError> {
        debug_assert!(!progress_interval.is_zero());
        let lock_mode = if shared { libc::LOCK_SH } else { libc::LOCK_EX };
        let path = repository_write_lock_path(main_root, repository);
        let file = open_repository_write_lock_file(main_root, &path)?;
        // Try without blocking first, so the uncontended path stays a single
        // syscall and the holder lookup only runs when it can actually help.
        // SAFETY: `file` is a live `File` opened above and still owned here, so
        // `as_raw_fd` yields a valid descriptor. `flock` takes the descriptor by
        // value and only sets an advisory lock on it; it dereferences nothing
        // and cannot invalidate the borrow.
        let rc = unsafe { libc::flock(file.as_raw_fd(), lock_mode | libc::LOCK_NB) };
        if rc == 0 {
            let mut lock = Self {
                file,
                acquired_at: Instant::now(),
                acquired_at_ms: unix_now_ms(),
                queue_wait_ms: 0,
                holder_record: None,
                _compatibility_guard: None,
            };
            if !shared {
                lock.record_holder(
                    path,
                    "coordinated_operation",
                    session_id,
                    Some(operation_id),
                );
            }
            return Ok(lock);
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EWOULDBLOCK) {
            return Err(BrokerOpError::OperationIo {
                path,
                source: error,
            });
        }
        if queue_wait == QueueWait::Refuse {
            return Err(BrokerOpError::CoordinatedLockBusy {
                repository: repository.into(),
                holder: describe_holder()?,
                waited: "not waited for".into(),
                operation_id,
            });
        }
        // A coordinated operation that simply pauses is indistinguishable from one
        // that died. Showing the holder and periodic elapsed time keeps the wait
        // visible while preserving the caller supplied bound.
        let holder = describe_holder()?;
        eprintln!("[coordination] waiting for the {repository} write lock: {holder}");
        // Visible to `broker status` in other terminals for as long as this
        // process waits; dropped (and removed) on every exit from the loop.
        let mut registration = crate::waiters::WaitRegistration::start(
            main_root,
            session_id,
            crate::waiters::WAIT_COORDINATED_WRITE_LOCK,
            repository,
            &holder,
        );
        let waited = Instant::now();
        let _queue_span = crate::phase_telemetry::span("repository_write_lock_wait");
        let deadline = match queue_wait {
            QueueWait::Refuse => unreachable!("refused above"),
            QueueWait::Forever => None,
            QueueWait::Seconds(seconds) => Some(waited + Duration::from_secs(seconds)),
        };
        let mut next_progress = waited + progress_interval;
        loop {
            // No portable timed flock: poll so even an unbounded wait can report
            // progress. flock grants no FIFO order either way, so polling gives
            // up no queue position a blocking wait would have kept.
            // SAFETY: as above — `file` is live and owned by this function.
            let rc = unsafe { libc::flock(file.as_raw_fd(), lock_mode | libc::LOCK_NB) };
            if rc == 0 {
                break;
            }
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EWOULDBLOCK) {
                return Err(BrokerOpError::OperationIo {
                    path,
                    source: error,
                });
            }
            let now = Instant::now();
            if deadline.is_some_and(|deadline| now >= deadline) {
                return Err(BrokerOpError::CoordinatedLockBusy {
                    repository: repository.into(),
                    holder: describe_holder()?,
                    waited: humanize_duration(waited.elapsed().as_secs()),
                    operation_id,
                });
            }
            if now >= next_progress {
                // Progress is a diagnostic: a holder lookup that fails (a busy
                // database under exactly the contention being reported) must
                // not abort a wait that would otherwise acquire the lock.
                let holder = describe_holder().unwrap_or_else(|_| "holder unavailable".to_string());
                registration.update_holder(&holder);
                report_progress(&holder, waited.elapsed());
                next_progress = now + progress_interval;
            }
            let now = Instant::now();
            let mut sleep_for =
                OPERATION_LOCK_POLL_INTERVAL.min(next_progress.saturating_duration_since(now));
            if let Some(deadline) = deadline {
                sleep_for = sleep_for.min(deadline.saturating_duration_since(now));
            }
            if !sleep_for.is_zero() {
                std::thread::sleep(sleep_for);
            }
        }
        drop(_queue_span);
        drop(registration);
        eprintln!(
            "[coordination] acquired the {repository} write lock after {}",
            humanize_duration(waited.elapsed().as_secs())
        );
        let mut lock = Self {
            file,
            acquired_at: Instant::now(),
            acquired_at_ms: unix_now_ms(),
            queue_wait_ms: waited.elapsed().as_millis() as i64,
            holder_record: None,
            _compatibility_guard: None,
        };
        if !shared {
            lock.record_holder(
                path,
                "coordinated_operation",
                session_id,
                Some(operation_id),
            );
        }
        Ok(lock)
    }

    pub(super) fn hold_duration_ms(&self) -> i64 {
        self.acquired_at.elapsed().as_millis() as i64
    }
}
