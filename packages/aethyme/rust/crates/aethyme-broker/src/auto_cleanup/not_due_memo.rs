//! Sessions remembered as not yet due for retirement.

use super::*;

/// When each open session the abandonment window kept for recent activity
/// can first be due again: its newest activity (session row, checkout Git
/// metadata) plus the window. Activity only moves later, so until that time
/// the same judgement would keep it again; a pass skips it
/// (`retirement_not_due_memo_skips`) instead of re-reading its checkout on
/// every command. Skipping only delays a close: it never closes anything,
/// and the landed lane is still asked. A changed window discards the memo.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct NotDueMemo {
    pub(super) window_ms: i64,
    pub(super) sessions: std::collections::BTreeMap<i64, i64>,
}

/// A not-due time is at most one window away: Git metadata dated in the
/// future (a skewed clock, a restored checkout) or one that later vanishes
/// can delay a close by one window at most, never longer.
pub(super) fn clamp_not_due(due_at: i64, now: i64, window_ms: i64) -> i64 {
    due_at.min(now.saturating_add(window_ms.max(0)))
}

impl NotDueMemo {
    pub(crate) fn load(broker: &Broker, window_ms: i64, now: i64) -> Self {
        let mut memo = broker
            .store_ref()
            .meta_get(SESSION_RETIREMENT_NOT_DUE_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .filter(|memo| memo.window_ms == window_ms)
            .unwrap_or_else(|| Self {
                window_ms,
                ..Self::default()
            });
        memo.sessions.retain(|_, due_at| *due_at > now);
        memo
    }

    pub(crate) fn not_due(&self, session_id: i64, now: i64) -> bool {
        self.sessions
            .get(&session_id)
            .is_some_and(|due_at| *due_at > now)
    }

    pub(super) fn record(&mut self, broker: &Broker, session_id: i64, due_at: i64, now: i64) {
        let due_at = clamp_not_due(due_at, now, self.window_ms);
        if due_at <= now || self.sessions.get(&session_id) == Some(&due_at) {
            return;
        }
        self.sessions.insert(session_id, due_at);
        while self.sessions.len() > SESSION_RETIREMENT_NOT_DUE_MAX {
            let Some((&latest, _)) = self.sessions.iter().max_by_key(|(_, due_at)| **due_at) else {
                break;
            };
            self.sessions.remove(&latest);
        }
        crate::phase_telemetry::add("retirement_not_due_memo_recorded", Duration::ZERO);
        self.persist(broker);
    }
}
