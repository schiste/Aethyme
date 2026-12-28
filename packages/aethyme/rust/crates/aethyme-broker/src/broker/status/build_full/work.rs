//! Rows about work in progress: what was cut, pull requests, owners and
//! branches that moved.

use super::*;

pub(super) fn add_work_advice(
    budget_cut: &[&'static str],
    checkouts: Option<&std::collections::BTreeMap<i64, CheckoutInspection>>,
    unpushed_work: &crate::UnpushedWorkReport,
    refs: &RefFacts,
    overlap_pairs: &[crate::OverlapPair],
    now_ms: i64,
    advice: &mut Vec<StatusAdvice>,
) {
    let upstream_ref = &refs.upstream_ref;
    // A status that cannot read refs still reports everything else; the
    // unpushed count is context, not a precondition for any command.
    if let Some(row) = budget_cut_advice(
        budget_cut,
        checkouts,
        &unpushed_work.not_inspected_sessions,
        upstream_ref.as_deref(),
    ) {
        advice.push(row);
    }
    advice.extend(unpushed_work_advice(unpushed_work, now_ms));
    advice.extend(overlap_pair_advice(overlap_pairs));
}

pub(super) fn add_pr_advice(
    broker: &Broker,
    agents: &[AgentView],
    refs: &RefFacts,
    (now_ms, refresh): (i64, bool),
    deadline: Option<std::time::Instant>,
    advice: &mut Vec<StatusAdvice>,
    budget_cut: &mut Vec<&'static str>,
) {
    let before_deadline = || deadline.is_none_or(|deadline| std::time::Instant::now() < deadline);
    let baseline_ref = &refs.baseline_ref;
    let baseline_head = &refs.baseline_head;
    // Cached listing and local refs only: `status` never calls GitHub.
    if refresh && before_deadline() {
        advice.extend(broker.pr_overlap_advice(now_ms));
    } else if refresh {
        budget_cut.push("pr_overlap_refresh");
    } else {
        {
            let _span = crate::phase_telemetry::span("status_recorded_pr_overlap");
            advice.extend(broker.recorded_pr_overlap_advice(now_ms, baseline_head, baseline_ref));
        }
    }
    // Several sessions on one PR conflict by construction; name it.
    {
        let _span = crate::phase_telemetry::span("status_duplicate_work");
        advice.extend(broker.duplicate_work_advice(agents));
    }
    {
        let _span = crate::phase_telemetry::span("status_inactive_pr_owner");
        advice.extend(broker.inactive_pr_owner_advice(now_ms, agents));
    }
}

pub(super) fn add_ownership_advice(
    broker: &Broker,
    agents: &[AgentView],
    now_ms: i64,
    advice: &mut Vec<StatusAdvice>,
) -> Result<Vec<crate::OwnershipClaimView>, BrokerOpError> {
    // Who is driving a release or another named operation, and whether
    // they still are: two drivers race each other's merges and tags.
    let ownership_claims = {
        let _span = crate::phase_telemetry::span("status_ownership_claims");
        broker.ownership_claim_views(agents, now_ms)?
    };
    advice.extend(crate::ownership::ownership_claim_advice(
        &ownership_claims,
        now_ms,
    ));
    Ok(ownership_claims)
}

pub(super) fn add_branch_movement_advice(
    broker: &Broker,
    agents: &[AgentView],
    (overlaps, scope_overlaps): (&[crate::Overlap], &[crate::ScopeOverlap]),
    refresh: bool,
    deadline: Option<std::time::Instant>,
    advice: &mut Vec<StatusAdvice>,
    budget_cut: &mut Vec<&'static str>,
) {
    let before_deadline = || deadline.is_none_or(|deadline| std::time::Instant::now() < deadline);
    // A worktree stuck mid-merge cannot be classified or submitted.
    advice.extend(crate::overlap_pairs::mid_operation_advice(agents));
    // The default branch moving under a session: last fetched copy only.
    if refresh && before_deadline() {
        advice.extend(broker.behind_main_advice());
    } else if refresh && !budget_cut.contains(&"branch_drift") {
        budget_cut.push("branch_drift");
    }
    // Two sessions on one target: landing the shared edit first keeps
    // both on the default branch instead of chaining one onto the other.
    if refresh && before_deadline() {
        advice.extend(crate::shared_edit_advice::shared_edit_advice(
            &broker.repo,
            agents,
            overlaps,
            scope_overlaps,
        ));
    } else if refresh {
        budget_cut.push("shared_edit_classification");
    }
}
