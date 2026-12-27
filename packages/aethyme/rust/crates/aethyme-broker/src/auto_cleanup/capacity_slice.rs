//! What a capacity pass recorded about its slice of work.

use super::*;

/// Meta key of the background worker's last capacity removal slice.
pub(crate) const CAPACITY_REMOVAL_SLICE_KEY: &str = "auto_cleanup.capacity_removal";

/// What the background worker's last capacity removal slice did, kept under
/// its own meta key so the worker's later lanes cannot overwrite it. It says
/// why a slice removed nothing: no inventory yet, time ran out mid-lap, or
/// every examined checkout was kept, counted per keep code, with the ignored
/// directories that keep the most checkouts and the line that would release
/// each.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CapacityRemovalSlice {
    pub evaluated_at_ms: i64,
    /// What ran the slice: `pressure` (registered checkouts at three
    /// quarters of `[worktrees] max_checkouts`, the capacity limits) or
    /// `steady` (no pressure: checkouts whose work landed are removed at the
    /// steady background rate, so the count follows merges). Empty in a
    /// record written before the steady trigger existed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trigger: String,
    /// Checkouts the priority lane (merged pull request, due cleanup
    /// request) judged ahead of the oldest-first lap, and of those removed.
    /// The two lanes take turns, priority first, so the lap gets every
    /// other judgment of a pass.
    #[serde(default)]
    pub priority_examined: usize,
    #[serde(default)]
    pub priority_removed: usize,
    /// Checkouts the oldest-first lap judged, and of those removed.
    #[serde(default)]
    pub lap_examined: usize,
    #[serde(default)]
    pub lap_removed: usize,
    /// With trigger `steady`: the idle streak that set this slice's retry.
    /// It is `empty_laps` when the slice ended the lap (or moved nothing)
    /// with nothing removed, and 0 while the lap is unfinished and moving,
    /// because such a slice is due again a minute later whatever the
    /// streak.
    #[serde(default)]
    pub idle_streak: u32,
    /// With trigger `steady`: consecutive steady slices that reached the end
    /// of the closed-checkout lap (or moved nothing) without removing
    /// anything; each doubles the wait before the next (5, 10, 20, then 30
    /// minutes). A slice that removed nothing with the lap unfinished, or
    /// that pressure kept from running any pass
    /// (`pressure_before_selection`), leaves it unchanged; a removal resets
    /// it to 0.
    #[serde(default)]
    pub empty_laps: u32,
    /// Lap groups kept from the database alone (`lanes.removal_db_in_grace`
    /// and `lanes.removal_db_session_open`), and priority candidates left
    /// out of the priority lane for the same reasons, summed over the
    /// passes. None of them cost a Git process.
    #[serde(default)]
    pub db_in_grace: usize,
    #[serde(default)]
    pub db_session_open: usize,
    #[serde(default)]
    pub priority_db_skips: usize,
    /// Of `memo_skips`, how many per keep code.
    #[serde(default, skip_serializing_if = "AutoCleanupMemoHits::is_empty")]
    pub memo_hits: AutoCleanupMemoHits,
    /// Count and time of each check kind over the slice's passes
    /// (`lanes.removal_check_timings`, summed).
    #[serde(default, skip_serializing_if = "AutoCleanupCheckTimings::is_empty")]
    pub check_timings: AutoCleanupCheckTimings,
    /// Groups judged (`examined` plus the database keeps) per minute of
    /// selection time (`selection_ms`); 0 when nothing was judged.
    #[serde(default)]
    pub groups_judged_per_min: u64,
    /// Whether the worker run took this slice right after its previous one
    /// because that one stopped with the lap unfinished and nothing
    /// blocking (`run_slices` counts the run's slices).
    #[serde(default)]
    pub continued: bool,
    /// Whether the slice's passes reached the end of the closed-checkout lap
    /// (the cursor has no group left after it in a complete index).
    #[serde(default)]
    pub lap_completed: bool,
    /// Priority candidates the priority memo skipped, summed over the
    /// slice's passes (`lanes.removal_priority_memo_skips`).
    #[serde(default)]
    pub priority_memo_skips: usize,
    /// Examined checkouts kept from a remembered keep verdict (ignored
    /// content, uncommitted changes, unmarked tracked deletions, commits not
    /// contained) without judging them again, summed over the passes.
    #[serde(default)]
    pub memo_skips: usize,
    /// `removed`; `lock_busy` (another maintenance pass held the GC lock);
    /// `inventory_unavailable` (no complete checkout inventory before the
    /// deadline); `lap_unfinished` (time ran out before the closed-checkout
    /// lap reached its end); `out_of_time_before_selection` (the budget ran
    /// out before one removal pass started, see `budget_consumed_by`; retried
    /// after one minute); `pressure_before_selection` (pressure kept the
    /// slice from running any pass, see `pressure_seen`: memory pressure
    /// that stopped it retries after ten minutes; load only when the slice
    /// reached the pre-pass check with at least the minimum slice left and
    /// the bounded load wait left too little for a pass (stop `budget`),
    /// retrying after one minute; neither counts as an idle lap. A slice
    /// whose budget went on counting or other pre-selection work, or whose
    /// pass failed, stays `out_of_time_before_selection` whatever load it
    /// saw); `nothing_removable` (the lap ended and every examined
    /// checkout was kept or deferred).
    pub outcome: String,
    pub removed: usize,
    pub examined: usize,
    pub selected: usize,
    pub kept: usize,
    pub deferred: usize,
    /// Kept checkouts per machine-readable keep code (`kept[].code`).
    pub kept_by_code: std::collections::BTreeMap<String, usize>,
    /// Ignored paths keeping the most closed checkouts, with the
    /// `[cleanup] regenerable` line that would release a directory.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by_ignored: Vec<BlockedByIgnored>,
    /// Whether the checkout path index was complete when the slice ended.
    pub index_complete: bool,
    /// Closed-checkout groups after the planner cursor in the current lap.
    pub lap_remaining: usize,
    pub cursor_after_session_id: i64,
    pub cursor_high_water_session_id: i64,
    /// Removal passes the slice ran (one removal each at most).
    pub passes: usize,
    pub budget_ms: u64,
    /// Selection's inventory time (`lanes.removal_scan_ms`), summed.
    pub scan_ms: u64,
    /// Selection time including the inventory, summed.
    pub selection_ms: u64,
    /// Revalidation and removal time, summed.
    pub apply_ms: u64,
    /// Unattended pacer wait between removals.
    pub paced_ms: u64,
    pub elapsed_ms: u64,
    /// When the next slice with the same trigger may run; absent when a
    /// pressure slice removed something and the next one may run at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<i64>,
    /// Time the slice spent counting registered checkouts.
    #[serde(default)]
    pub count_ms: u64,
    /// Time from the slice start to its first removal pass (or to giving up).
    #[serde(default)]
    pub pre_selection_ms: u64,
    /// With outcome `out_of_time_before_selection`: what used the budget,
    /// `checkout_count` or `pre_selection`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_consumed_by: Option<String>,
    /// Time the removal passes' capacity-pressure probes took, summed.
    #[serde(default)]
    pub probe_ms: u64,
    /// What the removal passes' gate checks saw, summed
    /// (`lanes.removal_gate_checks`).
    #[serde(default, skip_serializing_if = "AutoCleanupGateChecks::is_empty")]
    pub gate_checks: AutoCleanupGateChecks,
    /// With outcome `inventory_unavailable`: what the inventory was waiting
    /// on (`capacity_probe`, `cohort_index`, `group_page`, `live_paths`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
    /// The checkout path index lap's position when the slice ended: the last
    /// session id indexed and the session id the lap runs to (done of total).
    #[serde(default)]
    pub index_after_session_id: i64,
    #[serde(default)]
    pub index_high_water_session_id: i64,
    /// Why the slice stopped: `cap` (made its allowance of removals),
    /// `budget` (too little time left for another pass), `memory_backoff`
    /// (critical memory pressure outlasted the pacer's pause budget, before a pass or
    /// while paying for a removal; ten-minute retry), `load_throttled`
    /// (load stayed elevated through a pre-pass check's bounded wait, so
    /// the slice made one removal and stopped; the next slice runs at the
    /// normal cadence but no sooner than `throttle_gap_ms`; load is never a
    /// back-off), `memory_warning_throttled` (memory pressure stayed at the
    /// warning level through the bounded wait: one removal, then at least
    /// two minutes, a hard retry; only critical pressure is
    /// `memory_backoff`), `slice_deadline` (the slice
    /// ended mid pacer wait; `pacer_unpaid_ms` is owed before the next
    /// slice), `yielded_to_foreground` (a foreground command waited for the
    /// GC lock), `nothing_selected` (a pass selected nothing and moved
    /// neither the lap nor the priority lane on), `lap_complete` (steady: a
    /// pass that selected nothing reached the end of the lap),
    /// `kept_only_limit` (its passes that removed nothing ran out),
    /// `lock_busy`, `failed` or `removal_failures` (Git failed to remove
    /// two checkouts after it had started deleting). Records written by
    /// older binaries may say `pacer_backoff` (memory or load pressure
    /// outlasted the pacer's pause budget).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// The slice's removal allowance; kept checkouts cost none of it.
    #[serde(default)]
    pub removal_cap: usize,
    /// Passes that removed nothing (the selected checkout was kept or
    /// deferred at the last step).
    #[serde(default)]
    pub kept_only_passes: usize,
    /// Checkouts Git failed to remove after it had started deleting; the
    /// slice stops after two.
    #[serde(default)]
    pub removal_failures: usize,
    /// Selection and revalidation budget of one pass.
    #[serde(default)]
    pub pass_budget_ms: u64,
    /// Time the passes held the GC lock, summed.
    #[serde(default)]
    pub lock_held_ms: u64,
    /// Time spent on a pass that found the GC lock held.
    #[serde(default)]
    pub lock_wait_ms: u64,
    /// Time the slice waited for the host-wide single-deleter slot right
    /// before its removals (each wait bounded).
    #[serde(default)]
    pub host_slot_wait_ms: u64,
    /// Time the slice held the host deleter slot: each removal and the
    /// pacer charge that paid for it, nothing else.
    #[serde(default)]
    pub host_slot_held_ms: u64,
    /// Of `host_slot_held_ms`, the time not spent in the rate limiter's
    /// sleep: Git deleting and the bookkeeping around it.
    #[serde(default)]
    pub host_slot_deleting_ms: u64,
    /// Times in this slice the host deleter slot stayed with another
    /// repository's worker through a bounded wait (a removal put off, or a
    /// charge that went on without it after handing it over).
    #[serde(default)]
    pub host_slot_busy: u64,
    /// Time the slice waited for a host-wide judging permit before it
    /// counted and judged.
    #[serde(default)]
    pub judge_permit_wait_ms: u64,
    /// Time the slice kept the GC lock free between passes beyond the pacer
    /// wait: a short fixed gap (long enough for a waiting command's poll)
    /// after a pass that removed nothing, and at least as long as the last
    /// pass held the lock after one that removed a checkout.
    #[serde(default)]
    pub lock_yield_ms: u64,
    /// Time Git spent removing checkouts, the only time credited against
    /// the pacer.
    #[serde(default)]
    pub git_removal_ms: u64,
    /// Time spent in the pressure checks before passes (memory waits and
    /// bounded load waits).
    #[serde(default)]
    pub pressure_wait_ms: u64,
    /// Time the pacer paused for memory pressure during the slice, pre-pass
    /// checks and removal charges together.
    #[serde(default)]
    pub memory_wait_ms: u64,
    /// Time the pacer waited for elevated load (or Linux I/O pressure)
    /// during the slice, each wait bounded, pre-pass checks and removal
    /// charges together.
    #[serde(default)]
    pub load_wait_ms: u64,
    /// Which pressure the slice saw: `memory`, `load` or `memory_and_load`;
    /// absent when it saw none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure_seen: Option<String>,
    /// A pre-pass check found load still elevated after its bounded wait,
    /// so the slice ran throttled (one removal at most).
    #[serde(default)]
    pub throttled: bool,
    /// How much the load throttle lengthened the wait before the next
    /// slice: with stop `load_throttled` under trigger `pressure`, the
    /// 30-second gap (instead of running again at once); 0 otherwise,
    /// including under `steady`, whose minute already exceeds it.
    #[serde(default)]
    pub throttle_gap_ms: u64,
    /// This slice's number in its worker run (1 for the run's first slice).
    #[serde(default)]
    pub run_slices: usize,
    /// Checkouts the worker run's slices removed so far, this one included.
    #[serde(default)]
    pub run_removed: usize,
    /// Wall time of the worker run so far, from when it took the host's
    /// deleter slot to the end of this slice.
    #[serde(default)]
    pub run_elapsed_ms: u64,
    /// Time the worker run's slices so far spent with Git deleting
    /// checkouts (`git_removal_ms`, summed).
    #[serde(default)]
    pub run_deleting_ms: u64,
    /// Time the worker run's slices so far spent waiting: pacer charges,
    /// pressure checks and GC lock gaps and waits (`paced_ms`,
    /// `pressure_wait_ms`, `lock_yield_ms` and `lock_wait_ms`, summed).
    #[serde(default)]
    pub run_waiting_ms: u64,
    /// `run_deleting_ms` and `run_waiting_ms` as whole percent of
    /// `run_elapsed_ms`: the worker run's duty cycle.
    #[serde(default)]
    pub run_deleting_pct: u64,
    #[serde(default)]
    pub run_waiting_pct: u64,
    /// Entries Git's own removal time paid for at the configured rate.
    #[serde(default)]
    pub pacer_credited_entries: u64,
    /// Entries the pacer slept for after the removals.
    #[serde(default)]
    pub pacer_charged_entries: u64,
    /// Pacer wait the slice deadline left unpaid; the next slice waits it.
    #[serde(default)]
    pub pacer_unpaid_ms: u64,
    /// Cache lane time this worker run keeps from capacity slices (0 when
    /// the cache lane is not due).
    #[serde(default)]
    pub cache_lane_reserved_ms: u64,
    /// The wait chosen before the next slice with the same trigger; absent
    /// when the next one may run at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_in_ms: Option<i64>,
}

impl CapacityRemovalSlice {
    /// Count `report`'s kept checkouts by code and carry its ignored-path
    /// blockers; the caller fills the outcome, position and timings.
    pub(crate) fn from_report(report: Option<&AutoCleanupReport>) -> Self {
        let Some(report) = report else {
            return Self::default();
        };
        let mut kept_by_code = std::collections::BTreeMap::<String, usize>::new();
        for kept in &report.kept {
            let code = if kept.code.is_empty() {
                kept_reason_code(&kept.reason).to_string()
            } else {
                kept.code.clone()
            };
            *kept_by_code.entry(code).or_default() += 1;
        }
        Self {
            removed: report.removed.len(),
            kept: report.kept.len(),
            deferred: report.deferred,
            kept_by_code,
            blocked_by_ignored: report.blocked_by_ignored.clone(),
            ..Self::default()
        }
    }
}
