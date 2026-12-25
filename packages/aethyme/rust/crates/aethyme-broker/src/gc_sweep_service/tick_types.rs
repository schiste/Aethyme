//! What is known about a tick that did not answer.

use super::*;

/// When the service last recorded a tick error and finished a pass, read
/// from its receipts without requiring the plan to verify.
pub(super) fn tick_timestamps(directory: &Path, uid: u32) -> (Option<u64>, Option<u64>) {
    let field = |name: &str, key: &str| {
        read_bounded_json(&directory.join(name), uid)
            .and_then(|value| value.get(key).and_then(Value::as_u64))
    };
    (
        field("last-error.json", "observed_at_unix_ms"),
        field("last-pass.json", "finished_at_unix_ms"),
    )
}

/// A managed tick that recorded its start and, for at least
/// [`TICK_BLOCKED_AFTER_MS`], neither a pass nor an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UnansweredTick {
    pub(super) started_at_unix_ms: u64,
    pub(super) pid: Option<u32>,
    /// Whether the process that wrote the receipt still runs, as far as this
    /// process can tell (`None` with no recorded pid: unverified).
    pub(super) process: Option<TickProcess>,
}

/// What this process can tell about a tick's process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TickProcess {
    /// It still runs (and, when its start was recorded and a table could be
    /// read, under the same start).
    Alive,
    /// No such process, or the pid provably belongs to another process.
    Gone,
    /// Neither the signal probe nor the native process listing could answer
    /// from this process (for example inside a sandbox).
    Unverified,
}

impl TickProcess {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Alive => "alive",
            Self::Gone => "gone",
            Self::Unverified => "unverified",
        }
    }
}

/// What a signal-0 probe said about a pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SignalAnswer {
    Exists,
    /// `ESRCH`: no process has the pid.
    NoSuchProcess,
    /// `EPERM` or anything else: proves nothing either way.
    Unanswered,
}
