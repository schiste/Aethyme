//! Remove small files that sessions and pull requests leave behind.
//!
//! Every session gets up to five lock files in `.aethyme/run`, and nothing
//! removed them: the busiest repository held 34,700, nearly all of cleaned
//! sessions. Every background review adds a log to `.aethyme/logs` (3,400
//! there). The detached worker removes both here, a bounded number per pass.
//!
//! A lock file goes only when its session is cleaned and closed for a day,
//! and only under its own lock, as `checkout_trash::reap_idle_lane_locks`
//! does. Whoever opens one of these locks checks after locking that the path
//! still names the locked file, so a taker that raced the removal gets an
//! error to retry, never a lock nobody else sees.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

mod sweep;

/// Broker meta key: when the last complete pass finished (epoch ms).
const LAST_PASS_KEY: &str = "session_run_files.last_pass_ms";
/// A complete pass is not repeated sooner than this.
const PASS_INTERVAL_MS: i64 = 60 * 60 * 1_000;
/// How long a session must be closed, and its lock file untouched.
const LOCK_MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// A review writes its log for minutes; a week leaves time to read it.
const REVIEW_LOG_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Files one pass removes at most, of each kind.
const REMOVE_CAP: usize = 2_000;
const LOCK_PREFIXES: [&str; 5] = [
    "session-operation-",
    "session-commit-",
    "session-submit-",
    "session-freshen-",
    "checkout-retirement-",
];
/// One pass starts no removal after this long.
const PASS_BUDGET: Duration = Duration::from_secs(20);

/// What one pass did, attached to the worker's metric line.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct RunFilePass {
    /// Kept: the session is open, closed but not cleaned, cleaned within
    /// the day, or not in the database.
    locks: sweep::Swept,
    review_logs: sweep::Swept,
}

impl crate::Broker {
    pub(crate) fn run_session_run_files_lane(&mut self) -> Option<RunFilePass> {
        self.run_session_run_files_lane_with(REMOVE_CAP)
    }

    fn run_session_run_files_lane_with(&mut self, cap: usize) -> Option<RunFilePass> {
        let now = crate::clock::epoch_ms();
        let last = self.store_ref().meta_get(LAST_PASS_KEY).ok().flatten();
        let last = last.and_then(|text| text.parse::<i64>().ok()).unwrap_or(0);
        if (0..PASS_INTERVAL_MS).contains(&now.saturating_sub(last)) {
            crate::phase_telemetry::add("session_run_files_skipped_not_due", Duration::ZERO);
            return None;
        }
        let _span = crate::phase_telemetry::span("session_run_files");
        let deadline = Instant::now() + PASS_BUDGET;
        let mut pass = RunFilePass::default();
        match (
            self.sessions_cleaned_before(now - LOCK_MIN_AGE.as_millis() as i64),
            crate::file_lock::repository_run_directory(self.main_root()),
        ) {
            (Ok(cleaned), Ok(run)) => {
                let _span = crate::phase_telemetry::span("session_run_files_locks");
                let of_cleaned_session = |name: &str, _: &Path| {
                    let id = LOCK_PREFIXES.iter().find_map(|prefix| {
                        let id = name.strip_prefix(prefix)?.strip_suffix(".lock")?;
                        id.parse::<i64>().ok()
                    })?;
                    Some(cleaned.contains(&id))
                };
                pass.locks = sweep::sweep(&run, cap, deadline, of_cleaned_session, |path| {
                    sweep::remove_idle_lock(path, LOCK_MIN_AGE)
                });
            }
            // Unknown sessions or an unsafe directory remove nothing.
            _ => pass.locks.failed += 1,
        }
        {
            let _span = crate::phase_telemetry::span("session_run_files_review_logs");
            let logs = self.main_root().join(".aethyme").join("logs");
            let old_review_log = |name: &str, path: &Path| {
                let number = name
                    .strip_prefix("review-on-push-pr")?
                    .strip_suffix(".log")?;
                number.parse::<u64>().ok()?;
                Some(sweep::is_file_older_than(path, REVIEW_LOG_MAX_AGE))
            };
            pass.review_logs = sweep::sweep(&logs, cap, deadline, old_review_log, |path| {
                std::fs::remove_file(path).map(|()| true)
            });
        }
        crate::phase_telemetry::attach(
            "session_run_files",
            serde_json::to_value(&pass).unwrap_or_default(),
        );
        if !pass.locks.stopped && !pass.review_logs.stopped {
            crate::warn_unrecorded(
                "record the session file pass",
                self.store_ref().meta_set(LAST_PASS_KEY, &now.to_string()),
            );
        }
        Some(pass)
    }

    /// Sessions whose checkout is cleaned and that were closed before `ms`.
    fn sessions_cleaned_before(&self, ms: i64) -> rusqlite::Result<HashSet<i64>> {
        self.store_ref()
            .connection()
            .prepare(
                "SELECT id FROM sessions
                 WHERE cleanup_state = 'cleaned' AND COALESCE(closed_at, updated_at) < ?1",
            )?
            .query_map([ms], |row| row.get(0))?
            .collect()
    }
}

#[cfg(test)]
mod tests;
