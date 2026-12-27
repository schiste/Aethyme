//! Retaining an old attachment or an unknown dispatch.

use super::*;

/// Explicitly account for a still-owned command on its old generation, allowing
/// a later controlled command at a different root. This does not stop children.
pub fn retain_old_attachment(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    agent: &Agent,
    command: &RunningCommand,
) -> Result<(), HandoffError> {
    let _guard = target::authorize(store, owner)?;
    if command.project != store.project_dir()
        || command.session != agent.session
        || command.nonce != agent.nonce
        || command.epoch != agent.epoch
    {
        return Err(HandoffError::Stale);
    };
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    if agent_current(&tx, owner, agent)? != "running" {
        return Err(HandoffError::Busy);
    };
    let active: Option<String> = tx.query_row(
        "SELECT current_handoff FROM local_agent_sessions WHERE target=?1 AND session=?2",
        params![agent.target, agent.session],
        |r| r.get(0),
    )?;
    if active.as_deref() != Some(command.handoff.as_str()) {
        return Err(HandoffError::Stale);
    };
    let changed=tx.execute("UPDATE local_agent_dispatches SET state='attached_old' WHERE id=?1 AND state IN ('acknowledged','leader_completed','leader_completed_old')",[command.dispatch.as_str()])?;
    if changed != 1 {
        return Err(HandoffError::Unknown);
    };
    tx.execute(
        "UPDATE local_agent_sessions SET phase='paused' WHERE target=?1 AND session=?2",
        params![agent.target, agent.session],
    )?;
    tx.commit()?;
    Ok(())
}

static RECONCILIATION: RecordSchema = schema("aethyme.handoff-retained-unknown/provisional-v0");

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetainedUnknown {
    pub(super) profile: String,
    pub(super) handoff: String,
    pub(super) session: String,
    pub(super) target: String,
    pub(super) generation: String,
    pub(super) source: String,
    pub(super) absolute_root: PathBuf,
    pub(super) old_epoch: String,
    pub(super) operator_epoch: String,
    pub(super) reason: String,
}

/// Explicit operator reconciliation: retain the unresolved dispatch as an old
/// attachment with unknown liveness. A live appointed agent's OS lock refuses
/// this action. It never certifies process death, retries the original operation,
/// revives an imported handle, retires a root, or authorizes new execution.
/// Reappointment and a new request still require fresh native authority.
pub fn retain_unknown_dispatch(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    session: &str,
    expected: &RecordId,
    reason: &str,
) -> Result<RecordId, HandoffError> {
    let _epoch = target::authorize(store, owner)?;
    let _archive = gc::archive_use(store)?;
    if !token(session) || reason.trim().is_empty() || reason.len() > 4096 {
        return Err(invalid("reconciliation binding"));
    };
    let _lock = session_lock(store, owner, session)?;
    let view = show(store, expected)?;
    if view.request.target != owner.target()
        || view.request.session != session
        || !matches!(view.state.as_str(), "dispatching" | "adopted")
    {
        return Err(HandoffError::Stale);
    };
    let decision = RetainedUnknown {
        profile: PROFILE.into(),
        handoff: expected.to_string(),
        session: session.into(),
        target: owner.target().into(),
        generation: view.request.generation.clone(),
        source: view.request.source.clone(),
        absolute_root: view.request.absolute_root.clone(),
        old_epoch: view.request.epoch.clone(),
        operator_epoch: owner.authority_epoch().as_str().into(),
        reason: reason.into(),
    };
    let record = record(&RECONCILIATION, &decision)?;
    let digest = archive::put_object(store, &record.canonical_bytes())?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (nonce,epoch,phase,current):(String,String,String,Option<String>)=tx.query_row("SELECT nonce,epoch,phase,current_handoff FROM local_agent_sessions WHERE target=?1 AND session=?2",params![owner.target(),session],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    if nonce != view.request.agent_nonce
        || epoch != view.request.epoch
        || !matches!(phase.as_str(), "running" | "unknown")
        || (phase == "running" && current.as_deref() != Some(expected.as_str()))
    {
        return Err(HandoffError::Stale);
    };
    let count:i64=tx.query_row("SELECT count(*) FROM local_agent_dispatches WHERE handoff=?1 AND state IN ('intent','acknowledged','unknown','leader_completed','leader_completed_old')",[expected.as_str()],|r|r.get(0))?;
    if count != 1 {
        return Err(HandoffError::Unknown);
    };
    let total: i64 = tx.query_row(
        "SELECT count(*) FROM local_agent_reconciliations",
        [],
        |r| r.get(0),
    )?;
    if total >= 4096 {
        return Err(invalid("reconciliation capacity"));
    };
    tx.execute(
        "INSERT INTO local_agent_reconciliations(id,handoff,body) VALUES(?1,?2,?3)",
        params![
            record.id().as_str(),
            expected.as_str(),
            record.canonical_bytes()
        ],
    )?;
    pin(&tx, &digest, record.id().as_str())?;
    tx.execute(
        "UPDATE local_agent_dispatches SET state='unknown' WHERE handoff=?1",
        [expected.as_str()],
    )?;
    tx.execute("UPDATE local_agent_sessions SET phase='paused',current_handoff=NULL WHERE target=?1 AND session=?2",params![owner.target(),session])?;
    tx.commit()?;
    Ok(record.id())
}
