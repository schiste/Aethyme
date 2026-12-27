//! Keep the broker database's history bounded without a reviewed plan.
//!
//! `gc plan` and `gc apply --confirm` remove events once they are older than
//! `terminal_events_days` (180 by default), when a person confirms the plan.
//! Nothing removed finished coordinated operations, guarded execution
//! receipts or per-session caches in broker meta. On the busiest repository
//! that was 2.9 GB in 120 days: 4.6 million events, nine tenths of them of
//! ten observational kinds, and 311,000 finished operations.
//!
//! The detached worker runs this lane. Its rules ([`rules::RULES`]) name what
//! expires, after how long, and what stays: rows of open sessions, unresolved
//! operations, the newest row a reader looks up, and every event kind that is
//! not listed. `terminal_events_days` shortens a rule, never lengthens it.
//!
//! The lane never holds the write lock while it looks for rows. It walks each
//! table by row id in small windows, reads the expired ids, and deletes them
//! in short transactions that check the same condition again. It then lets
//! other writers go first for as long as it held the lock. A cursor per rule
//! resumes the walk; a finished rule starts over after a while, for rows that
//! were kept because their session was still open.
//!
//! Deleted pages are reused by later rows. The file itself shrinks only when
//! it was created with incremental vacuum ([`space`]); rewriting an older
//! file needs a full `VACUUM`, which locks out every command and is never run
//! from here.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

mod rules;
mod space;
mod walk;

/// Broker meta key: [`State`].
const STATE_KEY: &str = "record_retention.state";
/// A complete pass is not repeated sooner than this.
const PASS_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// What bounds one pass.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Split between the rules, so a large backlog of one cannot starve the
    /// others.
    budget: Duration,
    rows_per_rule: u64,
    /// Rows one step of a walk looks at.
    window: u32,
    /// Rows one transaction deletes at most.
    batch: usize,
}

/// Only a backlog uses these up: at the 34 worker runs a day of the busiest
/// repository, its 3.3 million expired events take about a day. In a steady
/// state an hour's rows take seconds.
const DEFAULT_LIMITS: Limits = Limits {
    budget: Duration::from_secs(120),
    rows_per_rule: 100_000,
    window: 5_000,
    batch: 500,
};

/// Where each rule's walk is, kept across runs.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct State {
    #[serde(default)]
    last_pass_ms: i64,
    #[serde(default)]
    rules: BTreeMap<String, walk::Position>,
}

/// What one pass did, attached to the worker's metric line.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct RecordPass {
    rules: BTreeMap<&'static str, walk::Walked>,
    space: space::Space,
    /// A rule stopped at a limit or an error: the next run continues at once.
    capped: bool,
}

impl crate::Broker {
    /// One bounded pass. One meta read when it is not due.
    pub(crate) fn run_record_retention_lane(&mut self) -> Option<RecordPass> {
        self.run_record_retention_lane_with(DEFAULT_LIMITS, crate::clock::epoch_ms())
    }

    fn run_record_retention_lane_with(&mut self, limits: Limits, now: i64) -> Option<RecordPass> {
        let mut state: State = self
            .store_ref()
            .meta_get(STATE_KEY)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let since = now.saturating_sub(state.last_pass_ms);
        if (0..PASS_INTERVAL.as_millis() as i64).contains(&since) {
            crate::phase_telemetry::add("record_retention_skipped_not_due", Duration::ZERO);
            return None;
        }
        let _span = crate::phase_telemetry::span("record_retention");
        // An unreadable policy expires nothing.
        let policy_days = match crate::load_retention_policy_report(self.main_root()) {
            Ok(report) => report.policy.terminal_events_days.max(1),
            Err(error) => {
                crate::phase_telemetry::add("record_retention_policy_unreadable", Duration::ZERO);
                crate::warn_unrecorded("read the retention policy", Err::<(), _>(error));
                return None;
            }
        };
        let mut pass = RecordPass::default();
        let started = Instant::now();
        let count = rules::RULES.len() as u32;
        for (index, rule) in (1..).zip(rules::RULES) {
            let position = state.rules.entry(rule.name.to_string()).or_default();
            let walked = walk::walk(
                self.store().connection_mut(),
                rule,
                position,
                walk::Bounds {
                    limits,
                    now,
                    cutoff: now - i64::from(rule.keep_days.min(policy_days)) * rules::DAY_MS,
                    deadline: started + limits.budget * index / count,
                },
            );
            pass.capped |= !walked.finished;
            pass.rules.insert(rule.name, walked);
        }
        pass.space = space::return_free_pages(self.store_ref().connection());
        if !pass.capped {
            state.last_pass_ms = now;
        }
        crate::phase_telemetry::attach(
            "record_retention",
            serde_json::to_value(&pass).unwrap_or_default(),
        );
        crate::warn_unrecorded(
            "record the retention position",
            self.store_ref().meta_set(
                STATE_KEY,
                &serde_json::to_string(&state).unwrap_or_default(),
            ),
        );
        Some(pass)
    }
}

#[cfg(test)]
mod tests;
