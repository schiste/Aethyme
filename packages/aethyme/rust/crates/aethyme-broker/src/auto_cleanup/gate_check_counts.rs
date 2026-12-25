//! Counts of the gate checks a pass made.

use super::*;

/// Keep-reason prefixes of the gate check. Each contains the
/// `a gate may be running` needle, so all three keep code `gate_running`.
pub(crate) const GATE_RUNNING_OWN_SESSION: &str = "a gate may be running (own session)";

pub(crate) const GATE_RUNNING_PATH: &str = "a gate may be running (this checkout's path)";

pub(crate) const GATE_RUNNING_UNKNOWN_OWNER: &str = "a gate may be running (owner unknown)";

/// The `gate_keep` value of a `gate_running` keep reason, if it says which
/// witness kept the checkout.
pub(crate) fn gate_keep_kind(reason: &str) -> Option<&'static str> {
    [
        (GATE_RUNNING_OWN_SESSION, "own_session"),
        (GATE_RUNNING_PATH, "path"),
        (GATE_RUNNING_UNKNOWN_OWNER, "unknown_owner"),
    ]
    .into_iter()
    .find(|(needle, _)| reason.contains(needle))
    .map(|(_, kind)| kind)
}

/// What the gate check of automatic checkout removal saw, summed over the
/// checks of a pass (or of a capacity slice's passes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoCleanupGateChecks {
    /// Candidate checkouts the gate check judged.
    pub checks: usize,
    /// Repository-wide reads of the gate pidfiles and owner locks. Selection
    /// reads them once per pass; revalidation reads them fresh for each
    /// checkout immediately before removing it.
    pub scans: usize,
    /// Running-gate witnesses seen, summed over the checks.
    pub gates_seen: usize,
    /// Of those, witnesses attributed to the judged checkout: one of its own
    /// sessions' gates, or a gate whose recorded checkout overlaps it.
    pub attributed_here: usize,
    /// Witnesses positively identified as running in another checkout; they
    /// no longer keep the judged one.
    pub attributed_elsewhere: usize,
    /// Witnesses whose checkout no record identifies (an older binary's
    /// record, an unreadable or malformed one); each still keeps the checkout.
    pub unknown_owner: usize,
    /// Checks whose strict per-session inventory of the checkout's own
    /// sessions came back unknown (the run directory changed during the
    /// read, or a record could not be verified); each keeps the checkout.
    #[serde(default)]
    pub inventory_unknown: usize,
    /// Time the gate checks took, including the reads.
    pub elapsed_ms: u64,
}

impl AutoCleanupGateChecks {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn absorb(&mut self, other: &Self) {
        self.checks = self.checks.saturating_add(other.checks);
        self.scans = self.scans.saturating_add(other.scans);
        self.gates_seen = self.gates_seen.saturating_add(other.gates_seen);
        self.attributed_here = self.attributed_here.saturating_add(other.attributed_here);
        self.attributed_elsewhere = self
            .attributed_elsewhere
            .saturating_add(other.attributed_elsewhere);
        self.unknown_owner = self.unknown_owner.saturating_add(other.unknown_owner);
        self.inventory_unknown = self
            .inventory_unknown
            .saturating_add(other.inventory_unknown);
        self.elapsed_ms = self.elapsed_ms.saturating_add(other.elapsed_ms);
    }
}
