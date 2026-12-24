//! What a report admits.

use super::*;

impl Default for InsightsQuery {
    fn default() -> Self {
        Self {
            window: None,
            session_limit: 50,
            pull_request_limit: 50,
        }
    }
}

impl InsightsQuery {
    /// A query over the last `days` days, ending now.
    pub fn last_days(now_ms: i64, days: i64) -> Self {
        Self {
            window: Window::from_last_days(now_ms, days),
            ..Self::default()
        }
    }

    pub(super) fn admits(&self, ts: i64) -> bool {
        self.window.is_none_or(|window| window.contains(ts))
    }
}
