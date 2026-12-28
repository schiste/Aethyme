//! The phases whose cost grows with sessions and history.

use super::*;

pub(super) fn promoted_conflicts_phase(
    broker: &Broker,
    refresh: bool,
    deadline: Option<std::time::Instant>,
    budget_cut: &mut Vec<&'static str>,
    phase_timings_ms: &mut std::collections::BTreeMap<String, u64>,
) -> Result<Vec<PromotedConflict>, BrokerOpError> {
    let conflicts_started = std::time::Instant::now();
    let promoted_conflicts = if refresh {
        let (conflicts, cut) = broker.promoted_conflicts_within(deadline)?;
        if cut {
            budget_cut.push("promoted_conflicts");
        }
        conflicts
    } else {
        Vec::new()
    };
    phase_timings_ms.insert(
        "promoted_conflicts".into(),
        conflicts_started.elapsed().as_millis() as u64,
    );
    Ok(promoted_conflicts)
}

pub(super) fn checkouts_phase(
    agents: &[AgentView],
    refresh: bool,
    deadline: Option<std::time::Instant>,
    budget_cut: &mut Vec<&'static str>,
    phase_timings_ms: &mut std::collections::BTreeMap<String, u64>,
) -> Option<std::collections::BTreeMap<i64, CheckoutInspection>> {
    let checkouts_started = std::time::Instant::now();
    let checkouts = refresh.then(|| inspect_session_checkouts(agents, deadline));
    if checkouts.as_ref().is_some_and(|checkouts| {
        checkouts
            .values()
            .any(|inspection| *inspection == CheckoutInspection::NotInspected)
    }) {
        budget_cut.push("dirty_worktrees");
    }
    phase_timings_ms.insert(
        "checkouts".into(),
        checkouts_started.elapsed().as_millis() as u64,
    );
    checkouts
}

pub(super) fn unpushed_phase(
    broker: &Broker,
    agents: &[AgentView],
    (now_ms, refresh): (i64, bool),
    deadline: Option<std::time::Instant>,
    budget_cut: &mut Vec<&'static str>,
    phase_timings_ms: &mut std::collections::BTreeMap<String, u64>,
) -> Result<crate::UnpushedWorkReport, BrokerOpError> {
    // Before the drift assessment, the costliest and least urgent phase:
    // it gets whatever budget is left, and a cut there leaves the
    // per-session answers intact.
    let unpushed_started = std::time::Instant::now();
    let unpushed_work = if refresh {
        match broker.unpushed_work_within(now_ms, deadline) {
            Ok(report) => report,
            Err(_) if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) => {
                crate::UnpushedWorkReport {
                    not_inspected_sessions: agents.iter().map(|agent| agent.session.id).collect(),
                    ..crate::UnpushedWorkReport::default()
                }
            }
            Err(error) => return Err(error),
        }
    } else {
        crate::UnpushedWorkReport::default()
    };
    if !unpushed_work.not_inspected_sessions.is_empty() {
        budget_cut.push("unpushed_commits");
    }
    phase_timings_ms.insert(
        "unpushed".into(),
        unpushed_started.elapsed().as_millis() as u64,
    );
    Ok(unpushed_work)
}
