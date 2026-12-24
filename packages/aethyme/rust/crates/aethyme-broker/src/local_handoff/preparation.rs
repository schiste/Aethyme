//! Preparing and showing a handoff.

use super::*;

impl PreparedHandoff {
    pub fn id(&self) -> &RecordId {
        &self.id
    }
}

pub(super) fn mapping(
    prepared: &PreparedGeneration,
    owner: &ControllerOwner,
    grant: &QualifiedAcceptance<'_>,
) -> Result<(), HandoffError> {
    let intent = prepared.intent();
    let receipt = &grant.receipt().spec;
    if intent.target != owner.target()
        || intent.epoch != owner.authority_epoch().as_str()
        || intent.revision != receipt.revision
        || intent.source != receipt.source
        || intent.acceptance_binding != receipt.binding
        || Some(&intent.accepted_commit) != receipt.accepted_commit.as_ref()
        || Some(&intent.accepted_tree) != receipt.accepted_tree.as_ref()
    {
        return Err(HandoffError::Stale);
    };
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn prepare(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    agent: &Agent,
    broker: &mut Broker,
    carrier: &GitCarrier,
    grant: &QualifiedAcceptance<'_>,
    generation: &RecordId,
    operation: &str,
    expires_ms: i64,
) -> Result<PreparedHandoff, HandoffError> {
    let _archive = gc::archive_use(store)?;
    if agent.project != store.project_dir() || !token(operation) {
        return Err(invalid("request binding"));
    }
    let phase = agent_current(store.read_connection(), owner, agent)?;
    if phase != "paused" {
        return Err(HandoffError::Busy);
    };
    let prepared = generation::load_prepared(store, generation)?;
    mapping(&prepared, owner, grant)?;
    let t = now()?;
    if expires_ms <= t || expires_ms > grant.expires_ms() || expires_ms > t + 300_000 {
        return Err(invalid("handoff expiry"));
    }
    let spec = RequestSpec {
        profile: PROFILE.into(),
        operation: operation.into(),
        target: owner.target().into(),
        revision: prepared.intent().revision.clone(),
        epoch: agent.epoch.as_str().into(),
        session: agent.session.clone(),
        agent_nonce: agent.nonce.clone(),
        generation: generation.to_string(),
        prepared_receipt: prepared.receipt().to_string(),
        source: prepared.intent().source.clone(),
        absolute_root: prepared.absolute_root().to_owned(),
        acceptance_binding: prepared.intent().acceptance_binding.clone(),
        expires_ms,
    };
    let record = record(&REQUEST, &spec)?;
    let digest = archive::put_object(store, &record.canonical_bytes())?;
    let guard = acceptance::current_guard(store, owner, broker, carrier, grant)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    if agent_current(&tx, owner, agent)? != "paused" {
        return Err(HandoffError::Busy);
    };
    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT id,state FROM local_handoffs WHERE target=?1 AND session=?2 AND operation=?3",
            params![agent.target, agent.session, operation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((existing, state)) = existing {
        if existing != record.id().as_str() {
            return Err(invalid("operation binding"));
        }
        if state != "prepared" {
            return Err(HandoffError::Unknown);
        };
    } else {
        let count: i64 = tx.query_row("SELECT count(*) FROM local_handoffs", [], |r| r.get(0))?;
        if count >= 4096 {
            return Err(invalid("handoff capacity"));
        }
        tx.execute("INSERT INTO local_handoffs(id,target,session,operation,generation,body,state) VALUES(?1,?2,?3,?4,?5,?6,'prepared')",params![record.id().as_str(),agent.target,agent.session,operation,spec.generation,record.canonical_bytes()])?;
        pin(&tx, &digest, record.id().as_str())?;
    }
    guard.check_clock()?;
    if now()? >= expires_ms {
        return Err(HandoffError::Deadline);
    };
    tx.commit()?;
    Ok(PreparedHandoff {
        id: record.id(),
        spec,
    })
}

pub fn show(store: &CollaborationStore, handoff: &RecordId) -> Result<HandoffView, HandoffError> {
    let _archive = gc::archive_use(store)?;
    let row: Option<(Vec<u8>, String, Option<String>)> = store
        .read_connection()
        .query_row(
            "SELECT body,state,receipt FROM local_handoffs WHERE id=?1",
            [handoff.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((body, state, receipt)) = row else {
        return Err(HandoffError::Missing);
    };
    let request = decode(&REQUEST, handoff.as_str(), &body)?;
    if archive::read_object(store, &archive::ObjectDigest::of(&body))? != body {
        return Err(invalid("retained request"));
    }
    Ok(HandoffView {
        id: handoff.clone(),
        request,
        state,
        receipt: receipt.map(|s| id(&s)).transpose()?,
    })
}
