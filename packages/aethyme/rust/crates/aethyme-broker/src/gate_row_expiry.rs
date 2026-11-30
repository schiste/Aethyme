//! Expire aged `gate_results` rows, and the logs they name, without a reviewed plan.
//!
//! `gc plan` and `gc apply --confirm` remove a gate result row once it is
//! older than `gate_results_days`, together with its log, but only when a
//! person reviews and confirms the plan, and nobody did: on the busiest
//! repository 904 of 2,290 rows were past the 30 days with 2,184 log files
//! (1.29 GB) still named by rows. The detached worker runs this lane once an
//! hour at most and removes a bounded slice of exactly those rows.
//!
//! Selection is `gc plan`'s own (`BrokerStore::gc_gate_candidates_on`): older
//! than the cutoff and the session not open or missing. The lane adds one
//! narrowing the plan lacks, a clearing marker row stays while an older row of
//! the same gate and tree remains, because the marker is what keeps that older
//! row from satisfying the cache. Deletion is `gc apply`'s own
//! (`BrokerStore::delete_gc_rows`), which re-reads every row and refuses the
//! batch if a row changed since it was selected.
//!
//! The gate cache has no age limit: a lookup returns the newest uncleared
//! conclusive row for the gate and tree however old it is. Expiring an old row
//! therefore only turns a future cache hit on that exact tree into a miss that
//! re-runs the gate, which is what the 30 day policy already accepts.
//!
//! Expiring a newer conclusive row can make an older uncleared row on a
//! long-open session the newest cache hit for its tree; `gc plan` shares this
//! and it is rare.
//!
//! A log is also unlinked only if its modification time is older than the row
//! cutoff and at least 24 h old: log names are deterministic, so a session-less
//! re-run may be writing the very file an expired row names, and its new row is
//! inserted only when the run ends. A younger file is left for the orphan lane.
//! A cursor in broker meta (`gate_rows.cursor_id`) moves each pass past the rows
//! it read, so rows kept for an unsafe log cannot fill the window forever.
//!
//! Order: rows first, then logs. A log is unlinked only after the transaction
//! that deleted its rows committed, and only if no remaining row names it, so
//! no row ever points at a deleted log for a cache hit to return. A crash or
//! a pacer refusal between the two leaves an orphan log, which the orphan lane
//! (`gate_log_retention`) removes after 24 h. The other order would leave a
//! row naming a missing log after a crash.
//!
//! A row whose log is a link, a non-regular entry or outside the gate log
//! directory stays (as in `gc plan`, which reports it as a blocker) and its
//! file is never touched. Unlinks use the orphan lane's directory guard (real
//! directory inside the repository, device and inode re-checked before every
//! unlink) and the unattended deletion pacer.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::gate_log_retention::{GateDir, LogState};

/// Broker meta key: when the last complete pass finished (epoch ms).
pub(crate) const LAST_PASS_KEY: &str = "gate_rows.last_pass_ms";
/// Broker meta key: the last row id a pass got past. The next pass reads the
/// rows after it, so rows kept for an unsafe log cannot fill the window for
/// good; a pass that reaches the end of the rows wraps it to 0.
pub(crate) const CURSOR_KEY: &str = "gate_rows.cursor_id";
/// A log is also kept while it was modified within this long, whatever the
/// row cutoff says.
pub(crate) const LOG_QUIET: Duration = Duration::from_secs(24 * 60 * 60);
/// A complete pass is not repeated sooner than this.
pub(crate) const PASS_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Rows one pass expires at most.
pub(crate) const EXPIRE_CAP: usize = 200;
/// Candidate rows one pass reads at most (rows kept for an unsafe log count).
pub(crate) const EXAMINE_CAP: usize = 1_000;
/// One pass starts no batch or unlink after this long.
pub(crate) const PASS_BUDGET: Duration = Duration::from_secs(10);

/// What bounds one pass.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) examine: usize,
    pub(crate) expire: usize,
    pub(crate) budget: Duration,
}

impl Limits {
    pub(crate) const DEFAULT: Limits = Limits {
        examine: EXAMINE_CAP,
        expire: EXPIRE_CAP,
        budget: PASS_BUDGET,
    };
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct GateRowPass {
    /// Candidate rows read.
    pub(crate) examined: u64,
    /// Rows deleted.
    pub(crate) expired: u64,
    /// Log files unlinked.
    pub(crate) logs_removed: u64,
    pub(crate) bytes_removed: u64,
    /// Rows in the table, and rows past the cutoff (kept ones included).
    pub(crate) rows_total: u64,
    pub(crate) rows_aged: u64,
    /// Aged rows kept because their session is open.
    pub(crate) kept_open_session: u64,
    /// Aged rows kept because they clear an older row.
    pub(crate) kept_clear_marker: u64,
    /// Candidates kept because their log is a link, not a regular file or
    /// outside the gate log directory.
    pub(crate) kept_unsafe_log: u64,
    /// Logs left because they were modified after the row cutoff or within
    /// the last 24 h: a re-run of the same gate and tree may be writing the
    /// file (log names are deterministic and its row is inserted only when
    /// the run ends). The orphan lane takes them once they are old.
    pub(crate) kept_log_recently_modified: u64,
    /// The row id the pass started after, and the one it left for the next.
    pub(crate) cursor_from: i64,
    pub(crate) cursor_to: i64,
    /// Logs left because another row still names them.
    pub(crate) log_still_named: u64,
    /// Expired rows whose log was already gone.
    pub(crate) log_missing: u64,
    pub(crate) policy_unreadable: u64,
    pub(crate) rows_unreadable: u64,
    pub(crate) dir_unresolved: u64,
    pub(crate) delete_failed: u64,
    pub(crate) unlink_failed: u64,
    pub(crate) dir_changed: u64,
    pub(crate) paced_stop: u64,
    /// A cap, the deadline, the pacer, a failed batch or a changed directory
    /// ended the pass before the selection was exhausted; the next run continues.
    pub(crate) capped: bool,
}

/// Whether a complete pass at `last_pass_ms` leaves the next one not due.
pub(crate) fn not_due(last_pass_ms: Option<i64>, now_ms: i64) -> bool {
    last_pass_ms.is_some_and(|last| {
        now_ms.saturating_sub(last) >= 0 && (now_ms - last) < PASS_INTERVAL.as_millis() as i64
    })
}

impl crate::Broker {
    /// One bounded pass of the aged gate row lane. Cheap when not due: one
    /// meta read; when due but nothing is aged, one selection query.
    pub(crate) fn run_gate_row_expiry_lane(&mut self) -> Option<GateRowPass> {
        self.run_gate_row_expiry_lane_with(Limits::DEFAULT, None)
    }

    /// `now_ms` overrides the clock for the age cutoff (tests only).
    pub(crate) fn run_gate_row_expiry_lane_with(
        &mut self,
        limits: Limits,
        now_override_ms: Option<i64>,
    ) -> Option<GateRowPass> {
        let now_ms = now_override_ms.unwrap_or_else(crate::clock::epoch_ms);
        let last = self
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok());
        if not_due(last, crate::clock::epoch_ms()) {
            crate::phase_telemetry::add("gate_row_expiry_skipped_not_due", Duration::ZERO);
            return None;
        }
        let _span = crate::phase_telemetry::span("gate_row_expiry");
        let mut pass = GateRowPass::default();
        let deadline = Instant::now() + limits.budget;
        self.expire_gate_rows(&mut pass, limits, now_ms, deadline);
        for (name, count) in [
            ("gate_row_expiry_policy_unreadable", pass.policy_unreadable),
            ("gate_row_expiry_rows_unreadable", pass.rows_unreadable),
            ("gate_row_expiry_dir_unresolved", pass.dir_unresolved),
            ("gate_row_expiry_delete_failed", pass.delete_failed),
            ("gate_row_expiry_unlink_failed", pass.unlink_failed),
            ("gate_row_expiry_dir_changed", pass.dir_changed),
            ("gate_row_expiry_paced_stop", pass.paced_stop),
            ("gate_row_expiry_kept_unsafe_log", pass.kept_unsafe_log),
            (
                "gate_row_expiry_kept_log_recently_modified",
                pass.kept_log_recently_modified,
            ),
        ] {
            for _ in 0..count.min(1_000) {
                crate::phase_telemetry::add(name, Duration::ZERO);
            }
        }
        crate::phase_telemetry::attach(
            "gate_row_expiry",
            serde_json::to_value(&pass).unwrap_or_default(),
        );
        if pass.cursor_to != pass.cursor_from {
            crate::warn_unrecorded(
                "record the gate row expiry cursor",
                self.store_ref()
                    .meta_set(CURSOR_KEY, &pass.cursor_to.to_string())
                    .map_err(|error| error.to_string()),
            );
        }
        let unreadable = pass.policy_unreadable + pass.rows_unreadable + pass.dir_unresolved > 0;
        if !pass.capped && !unreadable {
            crate::warn_unrecorded(
                "record the gate row expiry pass",
                self.store_ref()
                    .meta_set(LAST_PASS_KEY, &crate::clock::epoch_ms().to_string())
                    .map_err(|error| error.to_string()),
            );
        }
        Some(pass)
    }

    fn expire_gate_rows(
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

#[cfg(test)]
mod tests;
