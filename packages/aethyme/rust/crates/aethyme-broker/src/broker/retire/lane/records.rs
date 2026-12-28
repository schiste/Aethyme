//! The lane report, its run record and waiter notes.

use super::*;

/// One slice: the open sessions' paths and the run's open-file observation
/// are taken once per slice. A judgement that runs past its slice may hold
/// them longer; its move into the trash takes a fresh observation.
pub(in super::super) const RETIRE_LANE_SLICE: Duration = Duration::from_secs(5 * 60);

/// The longest one lane process runs; the next worker starts another while
/// closed checkouts still wait.
pub(super) const RETIRE_LANE_MAX: Duration = Duration::from_secs(60 * 60);

/// The gap between slices while the host is loaded or memory is at warning.
pub(super) const RETIRE_LANE_LOADED_GAP: Duration = Duration::from_secs(5);

/// The budget of the one process-listing probe a worker (before starting
/// the lane) and the lane (at its start) make.
pub(super) const RETIRE_LANE_LISTING_PROBE_BUDGET: Duration = Duration::from_secs(10);

/// What one lane process did, recorded as `checkout_retirement_lane` on
/// its metric row.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RetirementLaneReport {
    pub examined: usize,
    pub retired: usize,
    pub kept: std::collections::BTreeMap<String, usize>,
    /// Of all of the above, the closed adopted checkouts.
    pub adopted: AdoptedRetirementReport,
    pub slices: usize,
    pub paced_slices: usize,
    /// `backlog_done`, `cap`, `pressure`, `process_use_unknown`,
    /// `process_listing_refused`, `open_paths_unresolved`, `lane_present`,
    /// `no_pool` or `error`.
    pub end_reason: &'static str,
    pub elapsed_ms: u64,
}

/// How long a waiter's note beside a volume turn lock counts as fresh: a
/// waiter rewrites it at every poll.
const RETIRE_LANE_WAITER_FRESH_MS: i64 = 1_000;

/// The note a waiter for the turn lock at `path` keeps beside it.
pub(super) fn waiter_note_path(path: &Path) -> PathBuf {
    path.with_extension("waiting")
}

/// The process named by a fresh waiter note at `note`, if any.
pub(in super::super) fn fresh_waiter(note: &Path, now_ms: i64) -> Option<u32> {
    let text = std::fs::read_to_string(note).ok()?;
    let mut words = text.split_whitespace();
    let pid = match (words.next(), words.next()) {
        (Some("pid"), Some(pid)) => pid.parse().ok()?,
        _ => return None,
    };
    let at_ms: i64 = match (words.next(), words.next()) {
        (Some("at"), Some(at)) => at.parse().ok()?,
        _ => return None,
    };
    (now_ms.saturating_sub(at_ms) < RETIRE_LANE_WAITER_FRESH_MS).then_some(pid)
}

/// What the last lane runs did, for `broker status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RetirementLaneRecord {
    /// Lane runs in a row (that examined anything or ran a slice) that
    /// retired nothing; reset by a run that retired one.
    #[serde(default)]
    pub runs_without_retirement: u32,
    #[serde(default)]
    pub last_examined: usize,
    #[serde(default)]
    pub last_end_reason: String,
    /// The last run that ran a slice.
    #[serde(default)]
    pub last_at_ms: i64,
    /// When that run started: work signalled after it was not seen.
    #[serde(default)]
    pub last_started_ms: i64,
}

impl RetirementLaneRecord {
    /// Whether another lane run would find what the last one found: it
    /// reached the end with nothing to judge, no work was signalled since it
    /// started, and [`RETIRE_IDLE_RECHECK_MS`] has not passed (a remembered
    /// keep or an adopted checkout's age can run out without a signal).
    pub(in super::super) fn nothing_new(&self, work_signal_ms: i64, now_ms: i64) -> bool {
        self.last_end_reason == "backlog_done"
            && self.last_examined == 0
            && work_signal_ms < self.last_started_ms
            && (0..RETIRE_IDLE_RECHECK_MS).contains(&now_ms.saturating_sub(self.last_at_ms))
    }
}

/// The record after a lane run: a run that retired one resets the count;
/// one that ran no slice (another lane, no pool, refused listing) leaves it.
pub(crate) fn next_lane_record(
    previous: &RetirementLaneRecord,
    lane: &RetirementLaneReport,
    now_ms: i64,
) -> RetirementLaneRecord {
    let ran = lane.slices > 0;
    let runs_without_retirement = if lane.retired > 0 {
        0
    } else if ran {
        previous.runs_without_retirement.saturating_add(1)
    } else {
        previous.runs_without_retirement
    };
    RetirementLaneRecord {
        runs_without_retirement,
        last_examined: lane.examined,
        last_end_reason: lane.end_reason.to_string(),
        last_at_ms: if ran { now_ms } else { previous.last_at_ms },
        last_started_ms: if ran {
            now_ms.saturating_sub(i64::try_from(lane.elapsed_ms).unwrap_or(i64::MAX))
        } else {
            previous.last_started_ms
        },
    }
}
