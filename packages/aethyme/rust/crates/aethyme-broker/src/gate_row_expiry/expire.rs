//! Expiring gate rows in batches.

use super::*;

impl crate::Broker {
    pub(super) fn expire_gate_rows(
        &mut self,
        pass: &mut GateRowPass,
        limits: Limits,
        now_ms: i64,
        deadline: Instant,
    ) {
        let policy = {
            let _span = crate::phase_telemetry::span("gate_row_expiry_policy");
            match crate::load_retention_policy_report(self.main_root()) {
                Ok(report) => report.policy,
                Err(error) => {
                    // An unknown age limit expires nothing.
                    pass.policy_unreadable += 1;
                    crate::warn_unrecorded("read the retention policy", Err::<(), _>(error));
                    return;
                }
            }
        };
        // The same anchor `gc plan` uses: the start of the UTC day.
        let cutoff = crate::gc::cutoff(
            crate::gc::utc_day_floor_ms(now_ms),
            policy.gate_results_days,
        );
        let candidates = {
            let _span = crate::phase_telemetry::span("gate_row_expiry_select");
            let cursor = self
                .store_ref()
                .meta_get(CURSOR_KEY)
                .ok()
                .flatten()
                .and_then(|text| text.parse::<i64>().ok())
                .unwrap_or(0)
                .max(0);
            pass.cursor_from = cursor;
            pass.cursor_to = cursor;
            let kept = self.store_ref().gate_expiry_kept_counts(cutoff);
            let candidates =
                self.store_ref()
                    .gate_expiry_candidates(cutoff, limits.examine, cursor);
            match (kept, candidates) {
                (Ok(kept), Ok(candidates)) => {
                    (pass.rows_total, pass.rows_aged) = (kept.0, kept.1);
                    pass.kept_open_session = kept.2;
                    pass.kept_clear_marker = kept.3;
                    candidates
                }
                (kept, candidates) => {
                    // Rows that cannot be read are not expired.
                    pass.rows_unreadable += 1;
                    crate::warn_unrecorded(
                        "read aged gate rows",
                        kept.map(|_| ()).and(candidates.map(|_| ())),
                    );
                    return;
                }
            }
        };
        pass.examined = candidates.len() as u64;
        pass.capped = candidates.len() >= limits.examine;
        if candidates.is_empty() {
            // Nothing after the cursor: wrap to the start.
            pass.cursor_to = 0;
            return;
        }
        let Some(dir) = GateDir::resolve(self.main_root()) else {
            pass.dir_unresolved += 1;
            return;
        };

        let mut batch: Vec<(crate::GcRowCandidate, Option<PathBuf>)> = Vec::new();
        let mut remaining = limits.expire;
        let mut last_seen = pass.cursor_from;
        for candidate in candidates {
            if remaining == 0 {
                pass.capped = true;
                break;
            }
            last_seen = candidate.id;
            let log = candidate.gate_log_path.as_deref().map(PathBuf::from);
            match log.as_deref().map(|path| dir.inspect(path)) {
                Some(LogState::Unsafe(_)) => {
                    pass.kept_unsafe_log += 1;
                    continue;
                }
                Some(LogState::Missing) => pass.log_missing += 1,
                _ => {}
            }
            remaining -= 1;
            batch.push((candidate, log));
            if batch.len() == crate::error::GC_ROW_DELETE_BATCH_SIZE {
                if !self.expire_batch(pass, &dir, &mut batch, cutoff, deadline) {
                    return;
                }
                pass.cursor_to = last_seen;
            }
        }
        if !batch.is_empty() && !self.expire_batch(pass, &dir, &mut batch, cutoff, deadline) {
            return;
        }
        // Everything read has been handled: continue after it, or wrap when
        // the pass reached the end of the rows.
        pass.cursor_to = if pass.capped { last_seen } else { 0 };
    }

    /// Delete one batch of rows, then unlink the logs no row names any more.
    /// False ends the pass.
    fn expire_batch(
        &mut self,
        pass: &mut GateRowPass,
        dir: &GateDir,
        batch: &mut Vec<(crate::GcRowCandidate, Option<PathBuf>)>,
        cutoff: i64,
        deadline: Instant,
    ) -> bool {
        let taken = std::mem::take(batch);
        if Instant::now() >= deadline {
            pass.capped = true;
            return false;
        }
        let (rows, logs): (Vec<_>, Vec<_>) = taken.into_iter().unzip();
        let deleted = {
            let _span = crate::phase_telemetry::span("gate_row_expiry_delete");
            // `delete_gc_rows` re-reads every row and refuses the whole batch
            // when one changed or stopped being eligible; the event and queue
            // cutoffs only matter for those kinds, and none are in the batch.
            self.store().delete_gc_rows(&rows, 0, cutoff, 0)
        };
        match deleted {
            Ok(count) => pass.expired += count as u64,
            Err(error) => {
                pass.delete_failed += 1;
                pass.capped = true;
                crate::warn_unrecorded("expire aged gate rows", Err::<(), _>(error));
                return false;
            }
        }
        let names: BTreeSet<OsString> = logs
            .iter()
            .flatten()
            .filter_map(|path| path.file_name().map(OsString::from))
            .collect();
        let _span = crate::phase_telemetry::span("gate_row_expiry_unlink");
        for name in names {
            if Instant::now() >= deadline {
                pass.capped = true;
                return false;
            }
            let Some(text) = name.to_str() else {
                // A name that is not text cannot be matched against rows.
                pass.log_still_named += 1;
                continue;
            };
            match self.store_ref().gate_log_named_by_any_row(text) {
                Ok(false) => {}
                Ok(true) => {
                    pass.log_still_named += 1;
                    continue;
                }
                Err(error) => {
                    // Unknown references keep the log.
                    pass.rows_unreadable += 1;
                    pass.capped = true;
                    crate::warn_unrecorded("read gate log references", Err::<(), _>(error));
                    return false;
                }
            }
            // Re-judge the file at unlink time, not when the batch was chosen.
            let path = logs
                .iter()
                .flatten()
                .find(|path| path.file_name() == Some(name.as_os_str()))
                .cloned();
            let Some(path) = path else { continue };
            let len = match dir.inspect(&path) {
                LogState::Safe(len) => len,
                LogState::Missing => continue,
                LogState::Unsafe(_) => {
                    pass.kept_unsafe_log += 1;
                    continue;
                }
            };
            if log_recently_modified(&path, cutoff) {
                pass.kept_log_recently_modified += 1;
                continue;
            }
            if !crate::gc::unattended_pacing::before_unattended_unlink(Some(deadline)) {
                pass.paced_stop += 1;
                pass.capped = true;
                return false;
            }
            match dir.unlink(&name) {
                Ok(()) => {
                    pass.logs_removed += 1;
                    pass.bytes_removed += len;
                    crate::gc::unattended_pacing::after_unattended_unlink(len);
                }
                Err(_) if !dir.unchanged() => {
                    pass.dir_changed += 1;
                    pass.capped = true;
                    return false;
                }
                Err(_) => pass.unlink_failed += 1,
            }
        }
        true
    }
}

/// Whether the file was modified after the row cutoff or within 24 h (or its
/// time cannot be read): a log that young may belong to a run still writing it.
fn log_recently_modified(path: &std::path::Path, cutoff_ms: i64) -> bool {
    let Ok(modified) = std::fs::symlink_metadata(path).and_then(|metadata| metadata.modified())
    else {
        return true;
    };
    let cutoff = std::time::UNIX_EPOCH + Duration::from_millis(cutoff_ms.max(0) as u64);
    let quiet_since = std::time::SystemTime::now()
        .checked_sub(LOG_QUIET)
        .unwrap_or(std::time::UNIX_EPOCH);
    modified >= cutoff || modified >= quiet_since
}
