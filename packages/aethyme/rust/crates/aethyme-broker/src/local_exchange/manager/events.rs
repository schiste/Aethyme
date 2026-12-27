//! The stored event stream and its projection.

use super::*;

pub(super) fn cursor_row(
    store: &CollaborationStore,
    id: &RecordId,
) -> Result<Option<(StreamWitness, u64, u64, bool)>, ExchangeError> {
    let row:Option<(Vec<u8>,u64,u64,bool)>=store.read_connection().query_row("SELECT witness,position,snapshot_watermark,valid FROM local_exchange_streams WHERE binding=?1",[id.as_str()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    row.map(|(bytes, position, snapshot, valid)| {
        let stream: StreamWitness = serde_json::from_slice(&bytes)?;
        Cursor {
            stream: stream.clone(),
            position,
        }
        .validate()?;
        if snapshot > position {
            return Err(invalid("stored snapshot watermark"));
        }
        Ok((stream, position, snapshot, valid))
    })
    .transpose()
}

pub(super) fn save_event(
    tx: &Transaction<'_>,
    id: &RecordId,
    stream: &RecordId,
    event: &Event,
    digest: &ObjectDigest,
) -> Result<bool, ExchangeError> {
    let record = event.record()?;
    let existing:Option<(String,Vec<u8>)>=tx.query_row("SELECT id,body FROM local_exchange_events WHERE binding=?1 AND stream=?2 AND sequence=?3",params![id.as_str(),stream.as_str(),event.sequence],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    if let Some((old, body)) = existing {
        if old != record.id().as_str() || body != record.canonical_bytes() {
            return Err(invalid("event position reused"));
        }
        tx.execute("UPDATE local_exchange_events SET applied=0 WHERE binding=?1 AND stream=?2 AND sequence=?3 AND applied=2",params![id.as_str(),stream.as_str(),event.sequence])?;
        return Ok(false);
    }
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM local_exchange_events WHERE binding=?1",
        [id.as_str()],
        |r| r.get(0),
    )?;
    if count >= MAX_HISTORY_EVENTS {
        return Err(ExchangeError::Limit);
    }
    tx.execute("INSERT INTO local_exchange_events(binding,stream,sequence,id,body,applied) VALUES(?1,?2,?3,?4,?5,0)",params![id.as_str(),stream.as_str(),event.sequence,record.id().as_str(),record.canonical_bytes()])?;
    pin(tx, digest, record.id().as_str())?;
    Ok(true)
}

pub(super) fn project(
    tx: &Transaction<'_>,
    id: &RecordId,
    packet: &Metadata,
) -> Result<(), ExchangeError> {
    let record = packet.record()?;
    tx.execute("INSERT INTO local_exchange_projection(binding,packet,body) VALUES(?1,?2,?3) ON CONFLICT DO NOTHING",params![id.as_str(),record.id().as_str(),record.canonical_bytes()])?;
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM local_exchange_projection WHERE binding=?1",
        [id.as_str()],
        |r| r.get(0),
    )?;
    if count > MAX_VISIBLE_ITEMS as i64 {
        return Err(ExchangeError::Limit);
    }
    Ok(())
}

pub(super) fn require_stream(
    store: &mut CollaborationStore,
    peer: &AppointedPeer<'_>,
    proof: &CurrentPeer<'_>,
) -> Result<u64, ExchangeError> {
    if let Some((stream, position, _, valid)) = cursor_row(store, &peer.id)? {
        if stream != *proof.lease.stream() {
            revoke(store, &peer.id)?;
            return Err(ExchangeError::Incomplete);
        }
        if !valid {
            return Err(ExchangeError::Incomplete);
        }
        Ok(position)
    } else {
        Ok(0)
    }
}
