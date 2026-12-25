//! Describing an unanswered tick.

use super::*;

impl UnansweredTick {
    pub(super) fn process(&self) -> TickProcess {
        self.process.unwrap_or(TickProcess::Unverified)
    }

    pub(super) fn state(&self) -> &'static str {
        match self.process() {
            TickProcess::Alive => "tick_blocked",
            TickProcess::Gone => "tick_ended_without_receipt",
            TickProcess::Unverified => "tick_unverified",
        }
    }

    pub(super) fn describe(&self, now_unix_ms: u64) -> Value {
        let process = self.process();
        json!({
            "state": self.state(),
            "started_at_unix_ms": self.started_at_unix_ms,
            "minutes_since_start": now_unix_ms.saturating_sub(self.started_at_unix_ms) / 60_000,
            "pid": self.pid,
            "process": process.as_str(),
            "cause_hint": match process {
                TickProcess::Alive => TICK_BLOCKED_CAUSE,
                TickProcess::Gone => TICK_ENDED_CAUSE,
                TickProcess::Unverified => TICK_UNVERIFIED_CAUSE,
            },
            "person_action": match process {
                TickProcess::Alive => Some(TICK_BLOCKED_ACTION),
                TickProcess::Gone => None,
                TickProcess::Unverified => Some(TICK_UNVERIFIED_ACTION),
            },
        })
    }
}

/// Whether a tick that started at `started` is still unanswered at `now`:
/// no error and no finished pass at or after its start, and one full
/// service interval gone.
pub(super) fn tick_unanswered(
    started: u64,
    last_error_at_unix_ms: Option<u64>,
    last_pass_finished_unix_ms: Option<u64>,
    now_unix_ms: u64,
) -> bool {
    started > last_error_at_unix_ms.unwrap_or(0)
        && started > last_pass_finished_unix_ms.unwrap_or(0)
        && now_unix_ms.saturating_sub(started) >= TICK_BLOCKED_AFTER_MS
}
