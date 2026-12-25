//! Recorded checkout usage and removal attempts.

use super::*;

/// Passes shorter than this (a broker open's inline sweep) do not spend part
/// of their budget counting registered checkouts.
pub(super) const CAPACITY_PROBE_MIN_BUDGET: Duration = Duration::from_secs(1);

/// Meta key of the last linked-checkout count `git worktree list` gave, as
/// `{"count":N,"maximum":M,"at_ms":T}`. `broker start` records it on every
/// allocation and the background worker on every removal slice, so a pass
/// too short to run the listing (a broker open's inline sweep) and the
/// background worker's admission still see capacity pressure.
pub(crate) const CHECKOUT_USAGE_KEY: &str = "auto_cleanup.checkout_usage";

/// How long a recorded count stands in for a fresh one.
pub(super) const CHECKOUT_USAGE_MAX_AGE_MS: i64 = 15 * 60 * 1_000;

/// A recorded count this recent stands in for a fresh one in a long pass's
/// pressure probe (the worker records one at the start of every slice).
pub(super) const CHECKOUT_USAGE_REUSE_MS: i64 = 60 * 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct RecordedCheckoutUsage {
    pub(super) count: usize,
    pub(super) maximum: u32,
    pub(super) at_ms: i64,
}

/// Meta key prefix of the record automatic removal writes, before Git
/// deletes anything, for the checkout path that follows the prefix. Cleared
/// once the removal finished; a record left behind means it stopped part-way.
const REMOVAL_ATTEMPT_KEY_PREFIX: &str = "auto_cleanup.removal_attempt:";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct RemovalAttempt {
    pub(super) owner_session_id: i64,
    pub(super) head: String,
    pub(super) at_ms: i64,
}

pub(super) fn removal_attempt_key(worktree: &Path) -> String {
    format!("{REMOVAL_ATTEMPT_KEY_PREFIX}{}", worktree.to_string_lossy())
}

/// Registered linked checkouts at or above three quarters of the limit.
pub(super) fn usage_under_pressure(count: usize, maximum: u32) -> bool {
    maximum > 0 && count.saturating_mul(4) >= (maximum as usize).saturating_mul(3)
}
