//! Polling a dispatched command to completion.

use super::*;

/// Observe direct leader completion; descendant liveness remains unknown. Historical completion cannot change the new
/// session's dispatch state or publish a current agent result.
pub fn poll_command(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    agent: &Agent,
    command: &mut RunningCommand,
) -> Result<Completion, HandoffError> {
    poll_command_with(
        store,
        owner,
        agent,
        command,
        &mut |_| Ok(()),
        &mut || Ok(()),
    )
}

pub(super) fn poll_command_with(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    agent: &Agent,
    command: &mut RunningCommand,
    before: &mut dyn FnMut(&mut CollaborationStore) -> Result<(), HandoffError>,
    held: &mut dyn FnMut() -> Result<(), HandoffError>,
) -> Result<Completion, HandoffError> {
    let _guard = target::authorize(store, owner)?;
    if command.project != store.project_dir()
        || command.session != agent.session
        || command.nonce != agent.nonce
        || command.epoch != agent.epoch
    {
        return Err(HandoffError::Stale);
    }
    let Some(status) = command.child.try_wait()? else {
        return Ok(Completion::Running);
    };
    let code = status.code().unwrap_or(-1);
    command.settled = true;
    before(store)?;
    let current = match current_agent(store, owner, agent, command) {
        Ok(guard) => {
            // Reuse the actual writer reservation, without a stale-currentness
            // gap. Check the clock after all fallible work at the commit point.
            held()?;
            let result = account_leader(
                &guard._transaction,
                owner,
                agent,
                command,
                code,
                guard.check_clock().is_ok(),
            )?;
            // If expiry crosses the accounting statements, rewrite as historical
            // in the same uncommitted transaction; leader accounting still pauses.
            let result = if result == Completion::Current(code) && guard.check_clock().is_err() {
                account_leader(&guard._transaction, owner, agent, command, code, false)?
            } else {
                result
            };
            guard._transaction.commit()?;
            Some(result)
        }
        Err(_) => None,
    };
    if let Some(result) = current {
        return Ok(result);
    }
    // No current result authority is inferred from this fallback. It accounts
    // only the exact owned leader and retains descendant roots.
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = account_leader(&tx, owner, agent, command, code, false)?;
    tx.commit()?;
    Ok(result)
}

fn account_leader(
    tx: &rusqlite::Connection,
    owner: &ControllerOwner,
    agent: &Agent,
    command: &RunningCommand,
    code: i32,
    fresh: bool,
) -> Result<Completion, HandoffError> {
    agent_current(tx, owner, agent)?;
    let active: Option<String> = tx.query_row(
        "SELECT current_handoff FROM local_agent_sessions WHERE target=?1 AND session=?2",
        params![agent.target, agent.session],
        |r| r.get(0),
    )?;
    let state: String = tx.query_row(
        "SELECT state FROM local_agent_dispatches WHERE id=?1",
        [command.dispatch.as_str()],
        |r| r.get(0),
    )?;
    let current = fresh
        && active.as_deref() == Some(command.handoff.as_str())
        && matches!(state.as_str(), "acknowledged" | "leader_completed");
    let active_leader = active.as_deref() == Some(command.handoff.as_str())
        && matches!(
            state.as_str(),
            "acknowledged" | "leader_completed" | "leader_completed_old"
        );
    let completed_state =
        if !fresh || matches!(state.as_str(), "attached_old" | "leader_completed_old") {
            "leader_completed_old"
        } else {
            "leader_completed"
        };
    tx.execute(
        "UPDATE local_agent_dispatches SET state=?3,completion=?2 WHERE id=?1",
        params![command.dispatch.as_str(), code, completed_state],
    )?;
    if active_leader {
        tx.execute(
            "UPDATE local_agent_sessions SET phase='paused' WHERE target=?1 AND session=?2",
            params![agent.target, agent.session],
        )?;
    }
    Ok(if current {
        Completion::Current(code)
    } else {
        Completion::Historical(code)
    })
}
