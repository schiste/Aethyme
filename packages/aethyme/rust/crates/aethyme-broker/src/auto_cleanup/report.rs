//! The report of one pass.

use super::*;

/// Time and work each lane of one automatic maintenance pass received.
/// Removal frees checkout capacity and retirement only prepares it, so the
/// removal lane always keeps its own share of the pass (and the larger one
/// once registered checkouts reach three quarters of `max_checkouts`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoCleanupLanes {
    /// Registered linked checkouts were at or above three quarters of
    /// `[worktrees] max_checkouts` when the pass started.
    pub capacity_pressure: bool,
    /// Budget the session-retirement lane was given; 0 when unbounded.
    pub retirement_budget_ms: u64,
    pub retirement_elapsed_ms: u64,
    /// Budget left for closed-checkout removal; 0 when unbounded.
    pub removal_budget_ms: u64,
    /// Time the removal lane spent selecting, before revalidation and removal.
    pub removal_elapsed_ms: u64,
    /// Closed checkouts the removal lane judged in this pass.
    pub removal_examined: usize,
    /// Of those, kept checkouts skipped because the remembered keep verdict
    /// still matched their HEAD and ignored leftovers.
    pub removal_memo_skips: usize,
    /// Checkouts selection handed to revalidation and removal.
    #[serde(default)]
    pub removal_selected: usize,
    /// Part of the removal budget selection may not use, kept for the
    /// apply step's path verification and its first removal; 0 when
    /// unbounded.
    #[serde(default)]
    pub removal_apply_reserve_ms: u64,
    /// Time selection spent obtaining its inventory: finishing the checkout
    /// path index, reading a page of closed-checkout groups and resolving
    /// open sessions' paths.
    #[serde(default)]
    pub removal_scan_ms: u64,
    /// Selection judged nothing because no complete checkout inventory was
    /// available before its deadline (the path index was still mid-lap, or
    /// the deadline passed while reading it).
    #[serde(default)]
    pub removal_inventory_unavailable: bool,
    /// Closed-checkout groups selection judged ahead of its oldest-first lap
    /// because a session's pull request is recorded merged or its checkout
    /// cleanup request is due. Included in `removal_examined`.
    #[serde(default)]
    pub removal_priority_examined: usize,
    /// Of the checkouts selection handed on, those it judged ahead of the
    /// lap (`removal_priority_examined`), so a removal can be credited to
    /// the priority lane or to the lap.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub removal_priority_selected: usize,
    /// Priority candidates the priority memo skipped in this pass: judged
    /// within the re-judge interval with the same merged state, or kept for
    /// a reason only a state change lifts (adopted-only or unproven
    /// ownership, a legacy or missing spawn witness, a missing checkout
    /// directory, ignored leftovers) with that state unchanged.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub removal_priority_memo_skips: usize,
    /// Time the capacity-pressure probe took before selection's inventory.
    #[serde(default)]
    pub removal_probe_ms: u64,
    /// With `removal_inventory_unavailable`: what the inventory was waiting
    /// on when the deadline passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal_inventory_wait: Option<InventoryWait>,
    /// What the gate check saw in selection and revalidation.
    #[serde(default, skip_serializing_if = "AutoCleanupGateChecks::is_empty")]
    pub removal_gate_checks: AutoCleanupGateChecks,
    /// Lap groups kept from the database alone, before any Git process or
    /// worktree walk: a session inside the closed-worktree grace
    /// (`in_grace`), or an open session using the checkout
    /// (`session_open`). Not in `removal_examined`.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub removal_db_in_grace: usize,
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub removal_db_session_open: usize,
    /// Priority candidates left out of the priority lane for the same
    /// database reasons; the lap reports them when it reaches them, and a
    /// candidate whose grace ends becomes due through its cleanup request.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub removal_priority_db_skips: usize,
    /// Of `removal_memo_skips`, how many per keep code.
    #[serde(default, skip_serializing_if = "AutoCleanupMemoHits::is_empty")]
    pub removal_memo_hits: AutoCleanupMemoHits,
    /// Count and time of each check kind, selection and revalidation summed.
    #[serde(default, skip_serializing_if = "AutoCleanupCheckTimings::is_empty")]
    pub removal_check_timings: AutoCleanupCheckTimings,
}

/// What selection's checkout inventory was waiting on when it ran out of time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InventoryWait {
    /// The capacity-pressure probe used the deadline before the scan began.
    CapacityProbe,
    /// The checkout path index was mid-lap (its progress is kept and resumed).
    CohortIndex,
    /// Reading the page of closed-checkout groups.
    GroupPage,
    /// Resolving open sessions' checkout paths.
    LivePaths,
}

impl InventoryWait {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CapacityProbe => "capacity_probe",
            Self::CohortIndex => "cohort_index",
            Self::GroupPage => "group_page",
            Self::LivePaths => "live_paths",
        }
    }
}

/// Whether `deadline` had already passed at `instant`.
pub(super) fn deadline_expired_at(deadline: Option<Instant>, instant: Instant) -> bool {
    deadline.is_some_and(|end| instant >= end)
}

/// What one auto-cleanup pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoCleanupReport {
    /// Whether automatic checkout removal is enabled. Session retirement is
    /// governed separately by the retention policy.
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_error: Option<String>,
    pub evaluated_at_ms: i64,
    pub removed: Vec<AutoRemovedCheckout>,
    pub kept: Vec<AutoKeptCheckout>,
    /// Candidates, or one incomplete cleanup or retirement pass, left for
    /// later because its cursor or time budget did not allow completion (#460).
    pub deferred: usize,
    /// Open sessions this pass retired after the configured abandonment
    /// window and current holder-liveness checks allowed closure.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub sessions_retired: usize,
    /// Why an otherwise due session-retirement pass did not finish.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retirement_deferred_reasons: Vec<SessionRetirementDeferredReason>,
    /// Open sessions idle past `session_landed_after_hours` that the landed
    /// lane judged in this report.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub landed_sessions_examined: usize,
    /// Of those, the sessions it closed because their work is on the fetched
    /// default branch, their worktree is clean and no process holds them.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub landed_sessions_closed: usize,
    /// Sessions the landed lane kept, counted per machine-readable reason
    /// (`LandedSessionDecline::code`). A session the abandonment window
    /// closed afterwards is not counted here.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub landed_sessions_declined: std::collections::BTreeMap<String, usize>,
    /// Where the open-session retirement cursor stood when the report was
    /// written: successive passes resume after it instead of restarting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement_cursor: Option<SessionRetirementCursorPosition>,
    /// Milliseconds the landed lane spent judging sessions.
    #[serde(default, skip_serializing_if = "is_zero_ms")]
    pub landed_retirement_elapsed_ms: u64,
    /// Of `landed_sessions_examined`, the spawned sessions with every pull
    /// request merged that the shorter `session_merged_after_hours` window
    /// judged, and of `landed_sessions_closed`, the ones it closed.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub merged_pull_request_sessions_examined: usize,
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub merged_pull_request_sessions_closed: usize,
    /// Sessions this report closed, per lane reason
    /// (`merged_pull_request_landed`, `landed`, `abandoned`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sessions_closed_by_reason: std::collections::BTreeMap<String, usize>,
    /// Sessions past the abandonment window that the oldest-first lap asked
    /// that window first, closed or not.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub abandonment_sessions_examined: usize,
    /// Of those, the sessions the abandonment window closed.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub abandonment_sessions_closed: usize,
    /// Of those, the sessions it kept, per `AbandonmentKeepReason` code.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub abandonment_sessions_kept: std::collections::BTreeMap<String, usize>,
    /// Where the retirement cursor stood when the first pass of this report
    /// began, so a reader can tell whether the lap moved
    /// (`retirement_cursor` is where it ended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement_cursor_start: Option<SessionRetirementCursorPosition>,
    /// Sessions this report closed, per holder evidence (`gone`,
    /// `moved_on`, `lease_expired`, `unbound`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sessions_closed_by_holder_evidence: std::collections::BTreeMap<String, usize>,
    /// Closed sessions whose missing checkout the lane judged, finished
    /// (recorded as cleaned) and kept per reason, in this report.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub missing_checkout_examined: usize,
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub missing_checkout_finished: usize,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub missing_checkout_kept: std::collections::BTreeMap<String, usize>,
    /// When the retirement counts above were evaluated, when they were
    /// carried from an earlier report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement_evaluated_at_ms: Option<i64>,
    /// How the pass divided its budget between retirement and removal.
    /// Absent from reports written by the retirement-only worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lanes: Option<AutoCleanupLanes>,
    /// Ignored paths that keep closed checkouts, across every checkout the
    /// removal lane remembers keeping for ignored leftovers, most common
    /// first, each with the config line that would release it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by_ignored: Vec<BlockedByIgnored>,
    /// The background worker's last capacity removal slice, read from its
    /// own meta key when the report is shown (`gc plan`, `status`); never
    /// stored inside the report, so no later pass overwrites it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity_removal: Option<CapacityRemovalSlice>,
}
