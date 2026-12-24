//! Polling the stream and recovering a snapshot.

use super::*;

/// Fetch one bounded batch. Receipts, contiguous cursor advancement and the
/// advisory projection commit together; gaps remain in a bounded buffer.
pub fn poll(
    store: &mut CollaborationStore,
    peer: &AppointedPeer<'_>,
    operation: &str,
) -> Result<Cursor, ExchangeError> {
    let _local = authority::guard(store, &peer.epoch)?;
    let _lock = peer_lock(store, peer)?;
    reserve_observation(store, peer, operation)?;
    let _use = gc::archive_use(store)?;
    let proof = current(store, peer)?;
    let position = require_stream(store, peer, &proof)?;
    let cursor = Cursor {
        stream: proof.lease.stream().clone(),
        position,
    };
    let result = (|| {
        let events = peer.adapter.events(&*proof.lease, &cursor)?;
        if events.len() > MAX_BATCH_ITEMS {
            return Err(ExchangeError::Limit);
        }
        let stream = stream_id(&cursor.stream)?;
        let mut retained = Vec::new();
        let mut revision_proofs = Vec::new();
        let mut total_event_bytes = 0usize;
        let mut total_proof_objects = 0usize;
        let mut total_proof_snapshots = 0usize;
        for event in &events {
            if event.stream != cursor.stream {
                return Err(ExchangeError::Stale);
            }
            proof.visible(&peer.spec, &event.packet)?;
            let record = event.record()?;
            total_event_bytes = total_event_bytes
                .checked_add(record.canonical_bytes().len())
                .ok_or(ExchangeError::Limit)?;
            if total_event_bytes > MAX_SNAPSHOT_PAGE_BYTES {
                return Err(ExchangeError::Limit);
            }
            let proof = validate_revision_project_binding(store, &event.packet)?;
            if let Some(proof) = &proof {
                total_event_bytes = total_event_bytes
                    .checked_add(proof.object_bytes)
                    .ok_or(ExchangeError::Limit)?;
                total_proof_objects = total_proof_objects
                    .checked_add(proof.object_digests.len())
                    .ok_or(ExchangeError::Limit)?;
                total_proof_snapshots = total_proof_snapshots
                    .checked_add(proof.source_snapshots.len())
                    .ok_or(ExchangeError::Limit)?;
                if total_event_bytes > MAX_SNAPSHOT_RECOVERY_BYTES
                    || total_proof_objects > MAX_SNAPSHOT_RECOVERY_PROOF_OBJECTS
                    || total_proof_snapshots > MAX_SNAPSHOT_RECOVERY_PROOF_SNAPSHOTS
                {
                    return Err(ExchangeError::Limit);
                }
            }
            revision_proofs.push(proof);
            if event.sequence <= position {
                let known:bool=store.read_connection().query_row("SELECT EXISTS(SELECT 1 FROM local_exchange_events WHERE binding=?1 AND stream=?2 AND sequence=?3)",params![peer.id.as_str(),stream.as_str(),event.sequence],|r|r.get(0))?;
                if !known {
                    return Err(ExchangeError::Stale);
                }
            }
            retained.push(archive::put_object(store, &record.canonical_bytes())?);
        }
        let buffered = {
            let mut statement = store.read_connection().prepare(
                "SELECT id,body FROM local_exchange_events WHERE binding=?1 AND applied=0 ORDER BY sequence LIMIT ?2",
            )?;
            statement
                .query_map(
                    params![peer.id.as_str(), MAX_BUFFERED_EVENTS as i64 + 1],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
                )?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (id, body) in buffered {
            let event = event_from(&body, &id)?;
            if event.stream != cursor.stream {
                return Err(ExchangeError::Stale);
            }
            proof.visible(&peer.spec, &event.packet)?;
            validate_revision_project_binding(store, &event.packet)?;
        }
        let tx = store
            .connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for ((event, digest), proof) in events.iter().zip(&retained).zip(&revision_proofs) {
            save_event(&tx, &peer.id, &stream, event, digest)?;
            if let Some(proof) = proof {
                retain_revision_proof(&tx, proof)?;
            }
        }
        let mut next = position;
        loop {
            let seq = next.checked_add(1).ok_or(ExchangeError::Limit)?;
            let row:Option<(String,Vec<u8>)>=tx.query_row("SELECT id,body FROM local_exchange_events WHERE binding=?1 AND stream=?2 AND sequence=?3 AND applied=0",params![peer.id.as_str(),stream.as_str(),seq],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            let Some((id, body)) = row else {
                break;
            };
            let event = event_from(&body, &id)?;
            if event.stream != cursor.stream || event.sequence != seq {
                return Err(ExchangeError::Stale);
            }
            proof.visible(&peer.spec, &event.packet)?;
            project(&tx, &peer.id, &event.packet)?;
            tx.execute("UPDATE local_exchange_events SET applied=1 WHERE binding=?1 AND stream=?2 AND sequence=?3",params![peer.id.as_str(),stream.as_str(),seq])?;
            next = seq;
        }
        let buffered: i64 = tx.query_row(
            "SELECT count(*) FROM local_exchange_events WHERE binding=?1 AND applied=0",
            [peer.id.as_str()],
            |r| r.get(0),
        )?;
        if buffered > MAX_BUFFERED_EVENTS as i64 {
            return Err(ExchangeError::Limit);
        }
        tx.execute("INSERT INTO local_exchange_streams(binding,witness,position,snapshot_watermark,valid) VALUES(?1,?2,?3,0,1) ON CONFLICT(binding) DO UPDATE SET witness=excluded.witness,position=excluded.position,valid=1",params![peer.id.as_str(),serde_json::to_vec(&cursor.stream)?,next])?;
        proof.check_in(&tx, peer)?;
        tx.commit()?;
        Ok(Cursor {
            stream: cursor.stream.clone(),
            position: next,
        })
    })();
    if result.as_ref().err().is_some_and(is_revocation) {
        revoke(store, &peer.id)?;
    }
    result
}

/// Recover an expired/changed stream using a complete explicitly counted native
/// snapshot. Partial pages stay private memory and cannot advance durable state.
/// A crash retries from the last complete cursor under the remaining allowance.
pub fn recover_snapshot(
    store: &mut CollaborationStore,
    peer: &AppointedPeer<'_>,
    operation: &str,
) -> Result<Cursor, ExchangeError> {
    let _local = authority::guard(store, &peer.epoch)?;
    let _lock = peer_lock(store, peer)?;
    reserve_observation(store, peer, operation)?;
    let _use = gc::archive_use(store)?;
    let proof = current(store, peer)?;
    let old = cursor_row(store, &peer.id)?;
    if old
        .as_ref()
        .is_some_and(|(stream, _, _, _)| stream != proof.lease.stream())
    {
        revoke(store, &peer.id)?;
    }
    let result = (|| {
        let mut descriptor = None;
        let mut offset = 0;
        let mut items = Vec::new();
        let mut revision_proofs = Vec::new();
        let mut positions = BTreeSet::new();
        let mut packets = BTreeSet::new();
        let mut total_snapshot_bytes = 0usize;
        let mut total_proof_objects = 0usize;
        let mut total_proof_snapshots = 0usize;
        loop {
            proof.check()?;
            let page = peer
                .adapter
                .snapshot(&*proof.lease, descriptor.as_ref(), offset)?;
            page.validate_for(proof.lease.stream(), descriptor.as_ref(), offset)?;
            if old.as_ref().is_some_and(|(stream, position, _, _)| {
                stream == &page.snapshot.stream && page.snapshot.watermark < *position
            }) {
                return Err(ExchangeError::Stale);
            }
            descriptor = Some(page.snapshot.clone());
            for event in page.items {
                let event_bytes = event.record()?.canonical_bytes().len();
                total_snapshot_bytes =
                    add_snapshot_recovery_bytes(total_snapshot_bytes, event_bytes)?;
                proof.visible(&peer.spec, &event.packet)?;
                let proof = validate_revision_project_binding(store, &event.packet)?;
                if let Some(proof) = &proof {
                    total_snapshot_bytes =
                        add_snapshot_recovery_bytes(total_snapshot_bytes, proof.object_bytes)?;
                    total_proof_objects = total_proof_objects
                        .checked_add(proof.object_digests.len())
                        .ok_or(ExchangeError::Limit)?;
                    total_proof_snapshots = total_proof_snapshots
                        .checked_add(proof.source_snapshots.len())
                        .ok_or(ExchangeError::Limit)?;
                    if total_proof_objects > MAX_SNAPSHOT_RECOVERY_PROOF_OBJECTS
                        || total_proof_snapshots > MAX_SNAPSHOT_RECOVERY_PROOF_SNAPSHOTS
                    {
                        return Err(ExchangeError::Limit);
                    }
                }
                revision_proofs.push(proof);
                if !positions.insert(event.sequence) || !packets.insert(event.packet.record()?.id())
                {
                    return Err(invalid("duplicate complete snapshot item"));
                }
                items.push(event);
            }
            if items.len() > MAX_VISIBLE_ITEMS {
                return Err(ExchangeError::Limit);
            }
            match page.next_offset {
                Some(next) => offset = next,
                None => break,
            }
        }
        let desc = descriptor.ok_or(ExchangeError::Incomplete)?;
        if items.len() != desc.item_count as usize {
            return Err(ExchangeError::Incomplete);
        }
        let stream = stream_id(&desc.stream)?;
        let mut retained = Vec::new();
        for event in &items {
            retained.push(archive::put_object(
                store,
                &event.record()?.canonical_bytes(),
            )?);
        }
        let tx = store
            .connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        clear_projection(&tx, &peer.id)?;
        for ((event, digest), proof) in items.iter().zip(&retained).zip(&revision_proofs) {
            save_event(&tx, &peer.id, &stream, event, digest)?;
            if let Some(proof) = proof {
                retain_revision_proof(&tx, proof)?;
            }
            project(&tx, &peer.id, &event.packet)?;
            tx.execute("UPDATE local_exchange_events SET applied=1 WHERE binding=?1 AND stream=?2 AND sequence=?3",params![peer.id.as_str(),stream.as_str(),event.sequence])?;
        }
        tx.execute("INSERT INTO local_exchange_streams(binding,witness,position,snapshot_watermark,valid) VALUES(?1,?2,?3,?3,1) ON CONFLICT(binding) DO UPDATE SET witness=excluded.witness,position=excluded.position,snapshot_watermark=excluded.snapshot_watermark,valid=1",params![peer.id.as_str(),serde_json::to_vec(&desc.stream)?,desc.watermark])?;
        proof.check_in(&tx, peer)?;
        tx.commit()?;
        Ok(Cursor {
            stream: desc.stream,
            position: desc.watermark,
        })
    })();
    if result.as_ref().err().is_some_and(is_revocation) {
        revoke(store, &peer.id)?;
    }
    result
}

pub(super) fn add_snapshot_recovery_bytes(
    total: usize,
    next: usize,
) -> Result<usize, ExchangeError> {
    let total = total.checked_add(next).ok_or(ExchangeError::Limit)?;
    if total > MAX_SNAPSHOT_RECOVERY_BYTES {
        return Err(ExchangeError::Limit);
    }
    Ok(total)
}

/// Cached remote projection is accessible only after a fresh native lease.
/// Offline/expired/revoked peer data cannot silently regain current visibility.
pub fn projection(
    store: &mut CollaborationStore,
    peer: &AppointedPeer<'_>,
) -> Result<Vec<Metadata>, ExchangeError> {
    let _lock = peer_lock(store, peer)?;
    let proof = current(store, peer)?;
    require_stream(store, peer, &proof)?;
    let _use = gc::archive_use(store)?;
    let result = (|| {
        let rows = {
            let mut statement = store.read_connection().prepare(
                "SELECT packet,body FROM local_exchange_projection WHERE binding=?1 ORDER BY packet LIMIT 1025",
            )?;
            statement
                .query_map([peer.id.as_str()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        if rows.len() > MAX_VISIBLE_ITEMS {
            return Err(ExchangeError::Limit);
        }
        let mut packets = Vec::new();
        for (id, body) in rows {
            let packet = packet_from(&body, &id)?;
            proof.visible(&peer.spec, &packet)?;
            validate_revision_project_binding(store, &packet)?;
            packets.push(packet);
        }
        let tx = store
            .connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        proof.check_in(&tx, peer)?;
        tx.commit()?;
        Ok(packets)
    })();
    if result.as_ref().err().is_some_and(is_revocation) {
        revoke(store, &peer.id)?;
    }
    result
}
