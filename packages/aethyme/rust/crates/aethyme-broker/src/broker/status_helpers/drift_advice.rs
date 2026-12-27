//! Advice on a cut budget and a drifted checkout.

use super::*;

/// The row that says which refresh checks the inspection budget cut short
/// and for which sessions, so an incomplete answer is never read as a clean
/// one. `None` when nothing was cut.
pub(in super::super) fn budget_cut_advice(
    cut: &[&'static str],
    checkouts: Option<&std::collections::BTreeMap<i64, CheckoutInspection>>,
    unpushed_not_inspected: &[i64],
    upstream_ref: Option<&str>,
) -> Option<StatusAdvice> {
    if cut.is_empty() {
        return None;
    }
    let mut sessions: Vec<i64> = checkouts
        .into_iter()
        .flatten()
        .filter(|(_, inspection)| **inspection == CheckoutInspection::NotInspected)
        .map(|(id, _)| *id)
        .chain(unpushed_not_inspected.iter().copied())
        .collect();
    sessions.sort_unstable();
    sessions.dedup();
    let mut evidence = vec![format!("cut short: {}", cut.join(", "))];
    if !sessions.is_empty() {
        evidence.push(format!(
            "sessions not inspected: {}",
            sessions
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Some(StatusAdvice {
        id: "status.inspection-budget",
        severity: StatusAdviceSeverity::Notice,
        reason: "refresh checks stopped at the inspection time budget",
        summary: format!(
            "{} not completed within the {} ms inspection budget; what they did not reach is unknown, not clean",
            cut.join(", "),
            status_inspection_budget().as_millis()
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        // The unbounded reviewed path, for an operator who needs the answer
        // the budget cut off.
        commands: match upstream_ref {
            Some(upstream) if cut.contains(&"integration_drift") => vec![format!(
                "aethyme broker advanced integration reconcile --upstream {} --dry-run",
                shell_quote(upstream)
            )],
            _ => Vec::new(),
        },
    })
}

pub(in super::super) fn dirty_session_count(
    inspections: &std::collections::BTreeMap<i64, CheckoutInspection>,
) -> usize {
    inspections
        .values()
        .filter(|inspection| {
            matches!(inspection, CheckoutInspection::Read { dirty, .. } if !dirty.is_empty())
        })
        .count()
}

pub(in super::super) fn checkout_drift_advice(
    agent: &AgentView,
    actual_branch: &str,
    actual_head: &str,
    recorded_branch_head: Option<&str>,
) -> Option<StatusAdvice> {
    if actual_branch == agent.session.branch && recorded_branch_head == Some(actual_head) {
        return None;
    }

    let recorded_head = recorded_branch_head.map(short_commit).unwrap_or("missing");
    let worktree = shell_quote(&agent.session.worktree_path);
    let recorded_ref = shell_quote(&format!("refs/heads/{}", agent.session.branch));
    Some(StatusAdvice {
        id: "session.checkout-drift",
        severity: StatusAdviceSeverity::Blocked,
        reason: "checkout_branch_or_head_drifted",
        summary: format!(
            "session {} was recorded on branch {:?}, but its checkout is on {:?}; submit is blocked until the checkout identity is restored or re-adopted",
            agent.session.id, agent.session.branch, actual_branch
        ),
        session_id: Some(agent.session.id),
        queue_entry_id: None,
        evidence: vec![
            format!("recorded branch: {}", agent.session.branch),
            format!("actual branch: {actual_branch}"),
            format!("actual HEAD: {}", short_commit(actual_head)),
            format!("recorded branch HEAD: {recorded_head}"),
        ],
        commands: vec![
            format!("git -C {worktree} status --short --branch"),
            format!("git -C {worktree} rev-parse HEAD"),
            format!("git -C {worktree} rev-parse {recorded_ref}"),
        ],
    })
}
