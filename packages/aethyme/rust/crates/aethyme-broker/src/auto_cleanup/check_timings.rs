//! Time spent in each removal check.

use super::*;

/// How many checks of one kind ran and how long they took together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CheckTiming {
    pub count: u64,
    pub ms: u64,
}

impl CheckTiming {
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub(super) fn absorb(&mut self, other: &Self) {
        self.count = self.count.saturating_add(other.count);
        self.ms = self.ms.saturating_add(other.ms);
    }
}

/// Where judging closed checkouts spent its time, per check kind: the
/// database-only keep and the remembered-keep check (both free of Git), the
/// group inspection (Git discovery, spawn witness, ownership), the remote
/// default branch tip, and each proof of the verdict. Selection and
/// revalidation are summed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoCleanupCheckTimings {
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub database: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub memo: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub inspect: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub upstream: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub sessions: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub cohort: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub ownership: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub live_paths: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub leases: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub gates: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub status: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub ignored: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub containment: CheckTiming,
    #[serde(default, skip_serializing_if = "CheckTiming::is_empty")]
    pub blocker_listing: CheckTiming,
}

impl AutoCleanupCheckTimings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn absorb(&mut self, other: &Self) {
        self.database.absorb(&other.database);
        self.memo.absorb(&other.memo);
        self.inspect.absorb(&other.inspect);
        self.upstream.absorb(&other.upstream);
        self.sessions.absorb(&other.sessions);
        self.cohort.absorb(&other.cohort);
        self.ownership.absorb(&other.ownership);
        self.live_paths.absorb(&other.live_paths);
        self.leases.absorb(&other.leases);
        self.gates.absorb(&other.gates);
        self.status.absorb(&other.status);
        self.ignored.absorb(&other.ignored);
        self.containment.absorb(&other.containment);
        self.blocker_listing.absorb(&other.blocker_listing);
    }
}
