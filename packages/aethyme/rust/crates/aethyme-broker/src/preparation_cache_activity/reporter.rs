//! The reporter that emits progress lines and records.

use super::*;

impl Reporter {
    pub(super) fn enter(
        &mut self,
        operation: PreparationCacheOperation,
        detail: Option<String>,
        announce: bool,
    ) {
        self.close();
        let now_ms = now_ms();
        self.open = Some(Open {
            record: PreparationCacheActivity {
                schema: SCHEMA.into(),
                repository: self.repository.clone(),
                session_id: self.session_id,
                holder_pid: std::process::id(),
                operation,
                detail,
                items_done: 0,
                items_total: None,
                items_total_is_lower_bound: false,
                bytes_observed: None,
                lease_acquired_at_ms: self.lease_acquired_at_ms,
                operation_started_at_ms: now_ms,
                updated_at_ms: now_ms,
            },
            started: Instant::now(),
            announce,
            outcome: None,
        });
        // Write the record at once so other sessions see the new operation;
        // the first stderr line waits for the interval or `announce_now`.
        self.emit(Instant::now(), false);
    }

    pub(super) fn tick(&mut self, now: Instant) {
        if now < self.next_emit {
            return;
        }
        let announce = self.open.as_ref().is_some_and(|open| open.announce);
        self.emit(now, announce);
    }

    pub(super) fn emit(&mut self, now: Instant, print: bool) {
        self.next_emit = now + self.interval;
        let Some(open) = self.open.as_mut() else {
            return;
        };
        open.record.updated_at_ms = now_ms();
        if print {
            let line = progress_line(
                &open.record,
                now.saturating_duration_since(open.started),
                self.lease_acquired
                    .map(|acquired| now.saturating_duration_since(acquired)),
            );
            (self.sink)(&line);
        }
        if let Some(path) = self.path.as_deref() {
            match write_record(path, &open.record) {
                Ok(()) => self.wrote_record = true,
                // Diagnostics must never fail the preparation, and one
                // warning says it all.
                Err(error) if !self.warned_write => {
                    self.warned_write = true;
                    crate::warn_unrecorded(
                        "record preparation-cache activity (other sessions will not see it)",
                        Err::<(), _>(error),
                    );
                }
                Err(_) => {}
            }
        }
    }

    pub(super) fn close(&mut self) {
        let Some(open) = self.open.take() else {
            return;
        };
        self.summaries.push(open.summary());
    }
}
