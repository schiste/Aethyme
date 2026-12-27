//! Proving which agent is current for a target.

use super::*;

impl CurrentAgentGuard<'_> {
    pub fn check_clock(&self) -> Result<(), HandoffError> {
        if now()? >= self.expires_ms {
            return Err(HandoffError::Stale);
        };
        Ok(())
    }
}

pub fn current_agent<'a>(
    store: &'a mut CollaborationStore,
    owner: &'a ControllerOwner,
    agent: &'a Agent,
    command: &RunningCommand,
) -> Result<CurrentAgentGuard<'a>, HandoffError> {
    let guard = target::authorize(store, owner)?;
    if command.project != store.project_dir()
        || agent.project != store.project_dir()
        || command.session != agent.session
        || command.nonce != agent.nonce
        || command.epoch != agent.epoch
    {
        return Err(HandoffError::Stale);
    };
    if agent_current(store.read_connection(), owner, agent)? == "unknown" {
        return Err(HandoffError::Unknown);
    };
    let active: Option<String> = store.read_connection().query_row(
        "SELECT current_handoff FROM local_agent_sessions WHERE target=?1 AND session=?2",
        params![agent.target, agent.session],
        |r| r.get(0),
    )?;
    let state: String = store.read_connection().query_row(
        "SELECT state FROM local_agent_dispatches WHERE id=?1",
        [command.dispatch.as_str()],
        |r| r.get(0),
    )?;
    let request = show(store, &command.handoff)?;
    let receipt = request.receipt.as_ref().ok_or(HandoffError::Unknown)?;
    let body: Vec<u8> = store.read_connection().query_row(
        "SELECT body FROM local_adoption_receipts WHERE id=?1 AND handoff=?2",
        params![receipt.as_str(), command.handoff.as_str()],
        |r| r.get(0),
    )?;
    let adopted: AdoptionSpec = decode(&ADOPTION, receipt.as_str(), &body)?;
    if archive::read_object(store, &archive::ObjectDigest::of(&body))? != body
        || adopted.profile != PROFILE
        || adopted.handoff != command.handoff.as_str()
        || adopted.dispatch != command.dispatch.as_str()
        || adopted.generation != command.generation.as_str()
        || adopted.source != request.request.source
        || adopted.session != agent.session
        || adopted.agent_nonce != agent.nonce
        || adopted.epoch != agent.epoch.as_str()
        || adopted.absolute_root != command.root
        || adopted.absolute_root != request.request.absolute_root
        || adopted.native_pid != command.child.id()
    {
        return Err(HandoffError::Stale);
    };
    let status = target::status(store, &agent.target)?;
    if active.as_deref() != Some(command.handoff.as_str())
        || !matches!(state.as_str(), "acknowledged" | "leader_completed")
        || request.state != "adopted"
        || request.request.agent_nonce != agent.nonce
        || request.request.session != agent.session
        || request.request.epoch != agent.epoch.as_str()
        || request.request.generation != command.generation.as_str()
        || status.revision.as_ref().map(RecordId::as_str) != Some(request.request.revision.as_str())
        || status.phase != target::Phase::Verifying
        || now()? >= request.request.expires_ms
    {
        return Err(HandoffError::Stale);
    };
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    check_target(&tx, &request.request, status.version)?;
    if agent_current(&tx, owner, agent)? == "unknown" {
        return Err(HandoffError::Unknown);
    }
    let current: Option<String> = tx.query_row(
        "SELECT current_handoff FROM local_agent_sessions WHERE target=?1 AND session=?2",
        params![agent.target, agent.session],
        |r| r.get(0),
    )?;
    let dispatch_state: String = tx.query_row(
        "SELECT state FROM local_agent_dispatches WHERE id=?1",
        [command.dispatch.as_str()],
        |r| r.get(0),
    )?;
    if current.as_deref() != Some(command.handoff.as_str())
        || !matches!(dispatch_state.as_str(), "acknowledged" | "leader_completed")
    {
        return Err(HandoffError::Stale);
    }
    Ok(CurrentAgentGuard {
        _transaction: tx,
        _epoch: guard,
        _owner: owner,
        _agent: agent,
        expires_ms: request.request.expires_ms,
    })
}

// Exact target admission while holding the database writer reservation. The
// version rejects stop/resume ABA even if the revision and phase return equal.
pub(super) fn check_target(
    conn: &rusqlite::Connection,
    request: &RequestSpec,
    version: i64,
) -> Result<(), HandoffError> {
    let (revision, phase, observed): (Option<String>, String, i64) = conn.query_row(
        "SELECT active_revision,phase,version FROM local_targets WHERE target=?1",
        [request.target.as_str()],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if revision.as_deref() != Some(request.revision.as_str())
        || phase != "verifying"
        || observed != version
        || now()? >= request.expires_ms
    {
        return Err(HandoffError::Stale);
    }
    Ok(())
}
