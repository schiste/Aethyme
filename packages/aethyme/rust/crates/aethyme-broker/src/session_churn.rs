//! How many sessions a repository creates, and how many of those were
//! avoidable (checkout lifecycle phase 6).
//!
//! The busiest repository creates about 328 sessions a day. Each new session
//! pays for a checkout to prepare and, later, to retire, and agents often
//! start a fresh session for follow-up work on the same task or PR instead of
//! reusing one. These counters make that visible in `broker status --json`
//! (`session_churn`) and in each command's phase counters, so the effect of
//! reusing by default can be read rather than assumed.
//!
//! The record is a bounded set of per-UTC-day buckets in the broker meta
//! table, written best effort: a failed write never fails the command that
//! caused the event.

use std::collections::BTreeMap;

use crate::BrokerStore;

/// Meta key: JSON map from UTC day number to that day's [`ChurnDay`].
pub(crate) const SESSION_CHURN_KEY: &str = "session_churn.days";
/// Days kept, today included.
const DAYS_KEPT: i64 = 7;
const DAY_MS: i64 = 86_400_000;

/// What one thing that happened is counted as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChurnEvent {
    /// `start` created a new session.
    StartNew,
    /// `start` reused an existing session instead of creating one.
    StartReuseHit,
    /// A new session was started while an idle or parked session already
    /// matched its task, PR or branch.
    StartDuplicateCandidate,
    /// A start printed a reuse suggestion instead of reusing (ambiguous or
    /// weak match).
    StartReuseSuggested,
    /// A session closed with no work had its checkout retired inline.
    CloseNoWorkInlineRetired,
}

impl ChurnEvent {
    /// The phase-telemetry counter and the key in the status summary.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::StartNew => "session_start_new",
            Self::StartReuseHit => "session_start_reuse_hit",
            Self::StartDuplicateCandidate => "session_start_duplicate_candidate",
            Self::StartReuseSuggested => "session_start_reuse_suggested",
            Self::CloseNoWorkInlineRetired => "session_close_no_work_inline_retired",
        }
    }
}

/// One UTC day's counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChurnDay {
    #[serde(default)]
    pub counts: BTreeMap<String, u64>,
    /// Starts whose checkout preparation was timed, and the time they spent.
    #[serde(default)]
    pub prepare_count: u64,
    #[serde(default)]
    pub prepare_ms_total: u64,
    #[serde(default)]
    pub prepare_ms_max: u64,
}

impl ChurnDay {
    fn absorb(&mut self, other: &ChurnDay) {
        for (name, count) in &other.counts {
            *self.counts.entry(name.clone()).or_default() += count;
        }
        self.prepare_count += other.prepare_count;
        self.prepare_ms_total += other.prepare_ms_total;
        self.prepare_ms_max = self.prepare_ms_max.max(other.prepare_ms_max);
    }
}

/// `session_churn` in `broker status --json`: additive, omitted until an
/// event has been recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct SessionChurnView {
    pub schema_version: u32,
    /// The current UTC day.
    pub today: ChurnDay,
    /// The kept days together (at most seven, today included).
    pub last_7_days: ChurnDay,
    pub days_recorded: usize,
}

fn read(store: &BrokerStore) -> BTreeMap<i64, ChurnDay> {
    store
        .meta_get(SESSION_CHURN_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn update(store: &BrokerStore, change: impl Fn(&mut ChurnDay)) {
    let day = crate::clock::epoch_ms() / DAY_MS;
    for _ in 0..4 {
        let before = store.meta_get(SESSION_CHURN_KEY).ok().flatten();
        let mut days: BTreeMap<i64, ChurnDay> = before
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        days.retain(|kept, _| *kept > day - DAYS_KEPT);
        change(days.entry(day).or_default());
        let Ok(text) = serde_json::to_string(&days) else {
            return;
        };
        match store.meta_compare_and_set(SESSION_CHURN_KEY, before.as_deref(), &text) {
            Ok(true) | Err(_) => return,
            Ok(false) => {}
        }
    }
}

/// Count `event` in the phase counters and in the durable status summary.
pub(crate) fn record(store: &BrokerStore, event: ChurnEvent) {
    crate::phase_telemetry::add(event.name(), std::time::Duration::ZERO);
    update(store, |day| {
        *day.counts.entry(event.name().to_string()).or_default() += 1;
    });
}

/// Count how long a start spent preparing the checkout (a new allocation or
/// a reuse's restore).
pub(crate) fn record_prepare(store: &BrokerStore, elapsed: std::time::Duration) {
    let ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    update(store, |day| {
        day.prepare_count += 1;
        day.prepare_ms_total = day.prepare_ms_total.saturating_add(ms);
        day.prepare_ms_max = day.prepare_ms_max.max(ms);
    });
}

/// The summary `broker status --json` carries; `None` before anything was
/// recorded.
pub(crate) fn view(store: &BrokerStore) -> Option<SessionChurnView> {
    let days = read(store);
    if days.is_empty() {
        return None;
    }
    let today = crate::clock::epoch_ms() / DAY_MS;
    let mut total = ChurnDay::default();
    for (day, record) in &days {
        if *day > today - DAYS_KEPT {
            total.absorb(record);
        }
    }
    Some(SessionChurnView {
        schema_version: 1,
        today: days.get(&today).cloned().unwrap_or_default(),
        last_7_days: total,
        days_recorded: days.len(),
    })
}
