//! Budgets proposed from observed values.

use super::{BudgetProposal, MIN_PROPOSAL_VALUES, MetricReport, PROPOSAL_HEADROOM};

/// Budget changes the evidence supports: the measured p95 with
/// [`PROPOSAL_HEADROOM`], proposed only for a declared budget with at least
/// [`MIN_PROPOSAL_VALUES`] successful runs, and only when it is over (raise)
/// or the proposal is under half of it (tighten). A budget the tooling
/// meets with ordinary headroom is left alone.
pub fn propose(reports: &[MetricReport]) -> Vec<BudgetProposal> {
    reports
        .iter()
        .filter(|m| m.count >= MIN_PROPOSAL_VALUES)
        .filter_map(|m| {
            let (current, p50, p95) = (m.budget?, m.p50?, m.p95?);
            let proposed = (p95 * PROPOSAL_HEADROOM).ceil().max(1.0) as u64;
            let reason = if m.status == "over" {
                "raise"
            } else if proposed.saturating_mul(2) < current {
                "tighten"
            } else {
                return None;
            };
            let key = match m.unit {
                "memory_mib" => m.metric.strip_prefix("memory.")?.to_string(),
                _ => m.metric.clone(),
            };
            Some(BudgetProposal {
                metric: m.metric.clone(),
                unit: m.unit,
                key,
                current,
                proposed,
                count: m.count,
                p50,
                p95,
                reason,
            })
        })
        .collect()
}
