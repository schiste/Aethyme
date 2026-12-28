//! Running submits, foreign processes and replaced installs.

use super::*;

pub(super) fn read_submits(
    broker: &Broker,
    agents: &[AgentView],
    (now_ms, refresh): (i64, bool),
    advice: &mut Vec<StatusAdvice>,
) -> Vec<crate::InFlightSubmit> {
    let in_flight_submits = if refresh {
        crate::submit_progress::in_flight_submits(&broker.main_root, now_ms)
    } else {
        crate::submit_progress::in_flight_for_sessions(
            &broker.main_root,
            now_ms,
            agents.iter().map(|agent| agent.session.id),
        )
    };
    advice.extend(stalled_submit_advice(&in_flight_submits));
    advice.extend(crate::operations::outcome_journal::outcome_journal_advice(
        broker.store_ref(),
        now_ms,
    ));
    in_flight_submits
}

pub(super) fn add_process_advice(
    broker: &Broker,
    agents: &[AgentView],
    advice: &mut Vec<StatusAdvice>,
    phase_timings_ms: &mut std::collections::BTreeMap<String, u64>,
) -> bool {
    let foreign_started = std::time::Instant::now();
    // The main checkout is where agents gather before starting their own
    // sessions, so several of them there is normal, not co-tenancy.
    let main_checkout = broker.main_root.to_string_lossy();
    let live_worktrees: Vec<(i64, String)> = agents
        .iter()
        .filter(|agent| {
            matches!(
                agent.derived_status,
                SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
            ) && agent.session.worktree_path != main_checkout
        })
        .map(|agent| (agent.session.id, agent.session.worktree_path.clone()))
        .collect();
    let foreign = crate::session_holder::foreign_process_advice(&broker.store, &live_worktrees);
    let foreign_deferred = foreign.is_none();
    advice.extend(foreign.unwrap_or_default());
    let live_session_ids: Vec<i64> = agents
        .iter()
        .filter(|agent| {
            matches!(
                agent.derived_status,
                SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
            )
        })
        .map(|agent| agent.session.id)
        .collect();
    advice.extend(crate::install_replacement::advice(
        &broker.store,
        &live_session_ids,
        &crate::version::current_binary_build(),
    ));
    phase_timings_ms.insert(
        "foreign_processes".into(),
        foreign_started.elapsed().as_millis() as u64,
    );
    foreign_deferred
}
