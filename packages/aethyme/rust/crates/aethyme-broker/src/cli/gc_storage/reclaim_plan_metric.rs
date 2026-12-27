//! The metric and notes of a reclaim plan.

use super::*;

/// The `reclaim plan --json` document: the plan, plus how complete it is.
#[derive(serde::Serialize)]
pub(super) struct ReclaimPlanView<'a> {
    #[serde(flatten)]
    pub(super) plan: &'a crate::ReclaimPlan,
    /// False when discovery stopped early: the digest then authorizes nothing.
    pub(super) confirmable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) discovery: Option<&'a crate::reclaim::Discovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) sizing: Option<&'a crate::reclaim::SizingReport>,
}

/// What a plan's metric row records beyond the plan itself.
pub(super) struct ReclaimPlanPhases<'a> {
    pub(super) discovery: Option<&'a crate::reclaim::Discovery>,
    pub(super) sizing: Option<&'a crate::reclaim::SizingReport>,
    pub(super) discovery_ms: u64,
    pub(super) protection_ms: u64,
    pub(super) sizing_phases: SizingPhases,
    pub(super) full_scan: bool,
    pub(super) confirmable: bool,
}

/// The command-metric fields of one `reclaim plan`, so a slow or cut-off
/// plan leaves phase timings and counts in `command-metrics.jsonl`.
pub(super) fn reclaim_plan_metric_details(
    plan: &crate::ReclaimPlan,
    phases: ReclaimPlanPhases<'_>,
) -> serde_json::Value {
    let discovery = phases.discovery.cloned().unwrap_or_default();
    let sizing = phases.sizing.cloned().unwrap_or_default();
    let measured = if phases.sizing.is_some() {
        sizing.measured
    } else {
        plan.candidates
            .iter()
            .filter(|candidate| candidate.bytes.is_some())
            .count()
    };
    let unmeasured = plan
        .candidates
        .iter()
        .filter(|candidate| candidate.bytes.is_none())
        .count();
    serde_json::json!({
        "phase_timings_ms": {
            "discovery": phases.discovery_ms,
            "protection": phases.protection_ms,
            "in_flight_wait": phases.sizing_phases.in_flight_wait_ms,
            "sizing": sizing.elapsed_ms,
        },
        "phase_counts": {
            "worktrees_scanned": discovery.worktrees_scanned,
            "worktrees_not_scanned": discovery.worktrees_not_scanned,
            "candidates": plan.candidates.len(),
            "measured": measured,
            "reused": sizing.reused,
            "unmeasured": unmeasured,
            "size_shares": phases.sizing_phases.size_shares,
        },
        "reclaim_plan": {
            "scope": if plan.scope.is_some() { "session" } else { "root" },
            "full_scan": phases.full_scan,
            "discovery_complete": phases.discovery.is_none_or(|discovery| discovery.complete),
            "budget_exhausted": sizing.budget_exhausted,
            "reused": sizing.reused > 0,
            "deferred_to_pid": sizing.deferred_to.as_ref().map(|holder| holder.pid),
            "confirmable": phases.confirmable,
        },
    })
}

/// The lines that explain an incomplete whole-root plan and how to finish it.
pub(super) fn reclaim_plan_notes(
    discovery: Option<&crate::reclaim::Discovery>,
    sizing: Option<&crate::reclaim::SizingReport>,
    now_ms: i64,
) -> Vec<String> {
    let mut notes = Vec::new();
    let mut incomplete = false;
    if let Some(sizing) = sizing {
        if sizing.reused > 0 {
            notes.push(format!(
                "reused: {} size(s) another whole-root plan measured in the last {} s",
                sizing.reused,
                crate::reclaim::SIZE_REUSE_WINDOW_MS / 1000
            ));
        }
        if sizing.unmeasured > 0 {
            incomplete = true;
            let why = match (&sizing.deferred_to, sizing.budget_exhausted) {
                (Some(holder), _) => format!(
                    "another whole-root plan (pid {}, started {} s ago) is still measuring this root; re-run when it finishes to reuse its sizes",
                    holder.pid,
                    now_ms.saturating_sub(holder.started_at_ms).max(0) / 1000
                ),
                (None, true) => format!(
                    "the {} s sizing budget ran out",
                    sizing.budget_ms.unwrap_or_default() / 1000
                ),
                (None, false) => "they were not measured".into(),
            };
            notes.push(format!(
                "not measured: {} candidate(s), listed as unmeasured and not counted in the totals; {why}",
                sizing.unmeasured
            ));
        }
    }
    if let Some(discovery) = discovery.filter(|discovery| !discovery.complete) {
        incomplete = true;
        notes.push(format!(
            "partial: discovery stopped after its {} s budget with {} of {} worktree(s) scanned; this plan cannot be applied",
            discovery.budget_ms.unwrap_or_default() / 1000,
            discovery.worktrees_scanned,
            discovery.worktrees_scanned + discovery.worktrees_not_scanned
        ));
    }
    if incomplete {
        notes.push(
            "next: `aethyme broker gc reclaim plan --session <id>` for one session, or `aethyme broker gc reclaim plan --full-scan` for the whole root without budgets"
                .into(),
        );
    }
    notes
}
