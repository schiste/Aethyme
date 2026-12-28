//! How far integration has drifted from upstream and the default branch.

use super::*;

pub(super) fn assess_drift(
    broker: &Broker,
    refs: &RefFacts,
    integration_head: &str,
    refresh: bool,
    deadline: Option<std::time::Instant>,
    budget_cut: &mut Vec<&'static str>,
    phase_timings_ms: &mut std::collections::BTreeMap<String, u64>,
) -> Option<crate::IntegrationDriftAssessment> {
    let before_deadline = || deadline.is_none_or(|deadline| std::time::Instant::now() < deadline);
    let upstream_ref = &refs.upstream_ref;
    let upstream_head = &refs.upstream_head;
    let integration_contains_upstream = upstream_head.as_deref().and_then(|upstream| {
        if !before_deadline() {
            return None;
        }
        broker
            .repo
            .is_ancestor_checked(upstream, integration_head)
            .ok()
            .filter(|_| before_deadline())
    });
    if refresh && upstream_head.is_some() && integration_contains_upstream.is_none() {
        budget_cut.push("integration_drift");
    }
    let drift_started = std::time::Instant::now();
    let integration_reconciliation = match (upstream_ref.as_deref(), upstream_head.as_deref()) {
        (Some(upstream_ref), Some(upstream_head))
            if refresh && integration_contains_upstream == Some(false) =>
        {
            match broker.assess_integration_drift_within(
                upstream_ref,
                upstream_head,
                integration_head,
                deadline,
            ) {
                Ok(Some(assessment)) => Some(assessment),
                // Not assessed is not resolved: without an assessment
                // the drift row below keeps its unassessed severity.
                Ok(None) => {
                    budget_cut.push("integration_drift");
                    None
                }
                Err(_) => {
                    budget_cut.push("integration_drift");
                    None
                }
            }
        }
        (Some(_), Some(_)) if refresh && integration_contains_upstream.is_none() => {
            if !budget_cut.contains(&"integration_drift") {
                budget_cut.push("integration_drift");
            }
            None
        }
        _ => None,
    };
    phase_timings_ms.insert(
        "integration_drift".into(),
        drift_started.elapsed().as_millis() as u64,
    );
    integration_reconciliation
}

pub(super) fn add_leftover_advice(
    broker: &Broker,
    refs: &RefFacts,
    integration_head: &str,
    integration_reconciliation: Option<&crate::IntegrationDriftAssessment>,
    deadline: Option<std::time::Instant>,
    advice: &mut Vec<StatusAdvice>,
    budget_cut: &mut Vec<&'static str>,
) {
    let before_deadline = || deadline.is_none_or(|deadline| std::time::Instant::now() < deadline);
    if before_deadline() {
        match leftover_integration_advice(
            &broker.repo,
            integration_head,
            (&refs.baseline_ref, &refs.baseline_head),
            integration_reconciliation,
            broker.integration_ahead_of_local_default().as_ref(),
        ) {
            Ok(Some(row)) => advice.insert(0, row),
            Ok(None) if !before_deadline() => budget_cut.push("branch_drift"),
            Ok(None) => {}
            Err(_) => budget_cut.push("branch_drift"),
        }
    } else {
        budget_cut.push("branch_drift");
    }
}
