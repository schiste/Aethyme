//! Appointing the agent of a session.

use super::*;

impl Agent {
    pub fn session(&self) -> &str {
        &self.session
    }
}

pub(super) fn session_lock(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    session: &str,
) -> Result<ExclusiveFileLock, HandoffError> {
    let root = store.project_dir().join("agent-locks");
    std::fs::create_dir_all(&root)?;
    crate::host_state::protect_host_state_path(&root, true)?;
    let key = archive::ObjectDigest::of(format!("{}\n{session}", owner.target()).as_bytes()).hex();
    ExclusiveFileLock::try_acquire(open_lock_file(&root.join(format!("{key}.lock")))?)?
        .ok_or(HandoffError::Busy)
}

/// Reappointment fences earlier handles. Unknown native dispatch prevents it;
/// a stored adoption receipt does not recreate a live executor.
pub fn appoint(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    session: &str,
) -> Result<Agent, HandoffError> {
    let _guard = target::authorize(store, owner)?;
    if !token(session) {
        return Err(invalid("agent session"));
    }
    let lock = session_lock(store, owner, session)?;
    let nonce = crate::collaboration_capture::OperationId::mint()
        .map_err(|e| invalid(&e.to_string()))?
        .as_str()
        .to_owned();
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let phase: Option<String> = tx
        .query_row(
            "SELECT phase FROM local_agent_sessions WHERE target=?1 AND session=?2",
            params![owner.target(), session],
            |r| r.get(0),
        )
        .optional()?;
    if phase.as_deref().is_some_and(|p| p != "paused") {
        return Err(HandoffError::Unknown);
    }
    let count: i64 = tx.query_row("SELECT count(*) FROM local_agent_sessions", [], |r| {
        r.get(0)
    })?;
    if phase.is_none() && count >= 1024 {
        return Err(invalid("agent capacity"));
    }
    tx.execute("INSERT INTO local_agent_sessions(target,session,nonce,epoch,phase) VALUES(?1,?2,?3,?4,'paused') ON CONFLICT(target,session) DO UPDATE SET nonce=excluded.nonce,epoch=excluded.epoch,current_handoff=NULL,phase='paused'",params![owner.target(),session,nonce,owner.authority_epoch().as_str()])?;
    tx.commit()?;
    Ok(Agent {
        project: store.project_dir().to_owned(),
        target: owner.target().into(),
        session: session.into(),
        nonce,
        epoch: owner.authority_epoch().clone(),
        _lock: lock,
    })
}

pub(super) fn agent_current(
    conn: &rusqlite::Connection,
    owner: &ControllerOwner,
    agent: &Agent,
) -> Result<String, HandoffError> {
    if agent.target != owner.target() || agent.epoch != *owner.authority_epoch() {
        return Err(HandoffError::Stale);
    }
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT nonce,epoch,phase FROM local_agent_sessions WHERE target=?1 AND session=?2",
            params![agent.target, agent.session],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((nonce, epoch, phase)) = row else {
        return Err(HandoffError::Stale);
    };
    if nonce != agent.nonce || epoch != agent.epoch.as_str() {
        return Err(HandoffError::Stale);
    };
    Ok(phase)
}
