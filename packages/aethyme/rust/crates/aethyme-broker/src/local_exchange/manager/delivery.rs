//! Delivering queued packets.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Both variants describe a historical metadata acknowledgment only.
/// They grant no current remote visibility, source access or adoption.
pub enum Delivery {
    Acknowledged,
    AlreadyAcknowledged,
}

/// Each peer/message attempt is reserved before native I/O. Unknown results
/// keep the same message identity and consume the finite allowance on restart.
pub fn deliver(
    store: &mut CollaborationStore,
    peer: &AppointedPeer<'_>,
    sequence: i64,
) -> Result<Delivery, ExchangeError> {
    let _local = authority::guard(store, &peer.epoch)?;
    let _lock = peer_lock(store, peer)?;
    let _use = gc::archive_use(store)?;
    let (kind, payload, operation): (String, String, String) = store.read_connection().query_row(
        "SELECT kind,payload_record_id,operation_id FROM outbox WHERE sequence=?1",
        [sequence],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if kind != KIND && kind != "capture_receipt" {
        return Err(ExchangeError::Unsupported);
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let enabled: bool = tx.query_row(
        "SELECT enabled FROM local_exchange_bindings WHERE id=?1",
        [peer.id.as_str()],
        |r| r.get(0),
    )?;
    if !enabled {
        return Err(ExchangeError::Forbidden);
    }
    let staged: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_exchange_messages WHERE sequence=?1)",
        [sequence],
        |r| r.get(0),
    )?;
    if !staged {
        return Err(ExchangeError::Incomplete);
    }
    tx.execute("INSERT INTO local_exchange_deliveries(binding,sequence,attempts,acknowledged) VALUES(?1,?2,0,0) ON CONFLICT DO NOTHING",params![peer.id.as_str(),sequence])?;
    let (attempts,ack):(i64,bool)=tx.query_row("SELECT attempts,acknowledged FROM local_exchange_deliveries WHERE binding=?1 AND sequence=?2",params![peer.id.as_str(),sequence],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if ack {
        return Ok(Delivery::AlreadyAcknowledged);
    }
    if attempts >= i64::from(peer.spec.max_attempts) {
        return Err(ExchangeError::Limit);
    }
    tx.execute(
        "UPDATE local_exchange_deliveries SET attempts=attempts+1 WHERE binding=?1 AND sequence=?2",
        params![peer.id.as_str(), sequence],
    )?;
    tx.commit()?;
    let proof = current(store, peer)?;
    let result = (|| {
        let queued: Vec<u8> = store.read_connection().query_row(
            "SELECT body FROM local_exchange_messages WHERE sequence=?1",
            [sequence],
            |r| r.get(0),
        )?;
        let digest = ObjectDigest::of(&queued);
        let body = archive::read_object(store, &digest)?;
        let envelope = Record::decode(&body, &[&PACKET])?;
        let id = envelope.id();
        let packet = packet_from(&body, id.as_str())?;
        if kind == KIND {
            if id.as_str() != payload {
                return Err(invalid("outbox envelope identity"));
            }
        } else {
            validate_capture_envelope(store, &operation, &payload, &packet)?;
        }
        validate_revision_project_binding(store, &packet)?;
        proof.visible(&peer.spec, &packet)?;
        let record = packet.record()?;
        let ack = peer.adapter.send(&*proof.lease, &record)?;
        ack.validate_for(proof.lease.stream(), &id)?;
        let tx = store
            .connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("UPDATE local_exchange_deliveries SET acknowledged=1,ack=?3 WHERE binding=?1 AND sequence=?2",params![peer.id.as_str(),sequence,serde_json::to_vec(&ack)?])?;
        proof.check_in(&tx, peer)?;
        tx.commit()?;
        Ok(Delivery::Acknowledged)
    })();
    if result.as_ref().err().is_some_and(is_revocation) {
        revoke(store, &peer.id)?;
    }
    result
}

pub(super) fn reserve_observation(
    store: &mut CollaborationStore,
    peer: &AppointedPeer<'_>,
    operation: &str,
) -> Result<(), ExchangeError> {
    if !token(operation) {
        return Err(invalid("observation operation"));
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let attempts: Option<i64> = tx
        .query_row(
            "SELECT attempts FROM local_exchange_observations WHERE binding=?1 AND operation=?2",
            params![peer.id.as_str(), operation],
            |r| r.get(0),
        )
        .optional()?;
    if attempts.is_none() {
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM local_exchange_observations WHERE binding=?1",
            [peer.id.as_str()],
            |r| r.get(0),
        )?;
        if count >= MAX_OBSERVATION_OPERATIONS {
            return Err(ExchangeError::Limit);
        }
    }
    if attempts.unwrap_or(0) >= i64::from(peer.spec.max_attempts) {
        return Err(ExchangeError::Limit);
    }
    tx.execute("INSERT INTO local_exchange_observations(binding,operation,attempts) VALUES(?1,?2,1) ON CONFLICT(binding,operation) DO UPDATE SET attempts=attempts+1",params![peer.id.as_str(),operation])?;
    tx.commit()?;
    Ok(())
}
