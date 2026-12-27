//! The scheduled refresh and its backoff.

use super::*;

/// What `broker status` did about a stale or gone service binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScheduledRefresh {
    /// A detached `gc service status` was started to refresh the service.
    Started,
    /// An earlier attempt is recent: the next waits for its backoff, which
    /// doubles from one service interval to six hours while attempts leave
    /// the binding stale for the same current bundle.
    BackingOff,
    /// Another `broker status` holds the service's claim and decides.
    Contended,
    /// The claim's lock file could not be opened at all (for example a
    /// sandbox that denies writes): nothing was started.
    LockUnavailable,
    /// The scheduling receipt could not be written: nothing was started.
    ReceiptUnwritable,
    /// The background refresh could not be started.
    StartFailed,
}

impl ScheduledRefresh {
    /// The evidence line `broker status` adds to the service's advice.
    pub(crate) fn describe(self) -> &'static str {
        match self {
            Self::Started => {
                "a background `aethyme broker gc service status --json` was started to rebind the service to the current runtime"
            }
            Self::BackingOff => {
                "an automatic refresh was attempted recently; the next waits for its backoff (15 minutes, doubling to 6 hours while attempts fail)"
            }
            Self::Contended => "another command is deciding the automatic refresh right now",
            Self::LockUnavailable => {
                "the automatic refresh could not open the service's lock file from this process, so none was started"
            }
            Self::ReceiptUnwritable => {
                "the automatic refresh could not record its attempt, so none was started"
            }
            Self::StartFailed => "the automatic refresh could not be started",
        }
    }
}

/// The receipt `broker status` writes, under the service's installer claim,
/// before it starts a background refresh.
pub(super) const SCHEDULED_REFRESH_RECEIPT: &str = "refresh-scheduled.json";

pub(super) const SCHEDULED_REFRESH_SCHEMA: &str = "aethyme.gc-sweep-service-refresh-scheduled/v1";

/// The longest wait between automatic refresh attempts that keep failing.
pub(super) const SCHEDULED_REFRESH_MAX_BACKOFF_MS: u64 = 6 * 60 * 60 * 1000;

/// How long to wait after an attempt before the next, given how many
/// attempts in a row already left the binding stale: one service interval,
/// doubling, capped at six hours.
pub(super) fn scheduled_refresh_backoff_ms(failed_attempts: u64) -> u64 {
    let base = SERVICE_INTERVAL_SECONDS * 1000;
    let doublings = u32::try_from(failed_attempts.min(16)).unwrap_or(16);
    base.saturating_mul(1u64 << doublings)
        .min(SCHEDULED_REFRESH_MAX_BACKOFF_MS)
}

/// The bundle `managed_root` currently selects, by name.
pub(super) fn current_bundle(managed_root: &Path) -> Option<String> {
    current_selection(managed_root)?
        .parent()?
        .file_name()?
        .to_str()
        .map(str::to_string)
}
