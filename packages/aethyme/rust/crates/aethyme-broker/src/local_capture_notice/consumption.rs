//! Admitting, consuming and listing notices.

use super::*;

/// Drain, revalidate, and admit as one serialized owner tick. An ingress
/// writer cannot enqueue between the drain and the wave freeze.
pub(crate) fn admit_for_owner(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    policy: crate::local_wave::WavePolicy,
    now_ms: i64,
) -> Result<crate::local_wave::Admission, NoticeError> {
    // All owner ticks and notice writers follow archive -> response ->
    // authority -> ingress. The ingress lock remains held through admission.
    let _archive = crate::collaboration_gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    // `authorize` both validates the owner identity and holds the exact active
    // authority epoch. Keep this guard for the whole tick so inner operations
    // do not reacquire it beneath the ingress lock.
    let authority = target::authorize(store, owner)?;
    let _ingress = ingress_lock(store)?;
    consume_pending_locked(store, owner, &authority)?;
    owner_tick_hook();
    crate::local_wave::admit_after_notices(store, owner, policy, now_ms, &authority)
        .map_err(Into::into)
}

/// Consume queued notices while the caller owns archive, response, authority,
/// and ingress barriers. Every source tuple is re-read before making an
/// arrival available.
fn consume_pending_locked(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    _authority: &crate::local_authority::Guard,
) -> Result<ConsumeReport, NoticeError> {
    let mut statement = store.read_connection().prepare(
        "SELECT n.notice_id,n.body FROM local_capture_notices n
         JOIN local_capture_notice_outcomes o USING(notice_id)
         WHERE n.target=?1 AND o.status='pending'
         ORDER BY n.received_ms,n.notice_id LIMIT ?2",
    )?;
    let rows = statement
        .query_map(params![owner.target(), MAX_OWNER_TICK_NOTICES], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(statement);
    let mut report = ConsumeReport::default();
    for (id_text, bytes) in rows {
        report.examined += 1;
        let (id, body) = decode_notice(&id_text, &bytes)?;
        let revision_id = RecordId::parse(&body.revision)
            .map_err(|error| NoticeError::Invalid(error.to_string()))?;
        let current = target::status(store, owner.target())?;
        let stale_reason = if body.target != owner.target()
            || body.issuer != owner.issuer()
            || body.authority_epoch != owner.authority_epoch().as_str()
            || current.revision.as_ref() != Some(&revision_id)
        {
            Some("authority epoch or selected target revision changed")
        } else {
            let revision = target::load_revision(store, &revision_id)?;
            match validate_capture(store, &revision, &body.operation, &body.alias, Some(&body)) {
                Ok((_, true)) => None,
                Ok((_, false)) | Err(NoticeError::Stale) => {
                    Some("retained capture no longer matches the selected alias")
                }
                Err(error) => return Err(error),
            }
        };
        let now = now_ms()?;
        if let Some(detail) = stale_reason {
            store.connection().execute(
                "UPDATE local_capture_notice_outcomes SET status='stale',detail=?2,changed_ms=?3
                 WHERE notice_id=?1 AND status='pending'",
                params![id.as_str(), detail, now],
            )?;
            report.stale += 1;
        } else {
            crate::local_wave::available_under_owner_tick(
                store,
                owner,
                &body.alias,
                body.received_ms,
                _authority,
            )?;
            store.connection().execute(
                "UPDATE local_capture_notice_outcomes SET status='available',detail=NULL,changed_ms=?2
                 WHERE notice_id=?1 AND status='pending'",
                params![id.as_str(), now],
            )?;
            report.available += 1;
        }
    }
    Ok(report)
}

/// Read at most `limit` durable notice rows for operator reconciliation.
///
/// The limit bounds this response only. Terminal notice and outcome rows are
/// append-only and are not automatically pruned, so total project history can
/// grow over time.
pub fn list_for_target(
    store: &CollaborationStore,
    target_name: &str,
    limit: usize,
) -> Result<Vec<NoticeStatus>, NoticeError> {
    if !(1..=512).contains(&limit) {
        return Err(NoticeError::Invalid("notice listing bound".into()));
    }
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let mut statement = store.read_connection().prepare(
        "SELECT n.notice_id,n.operation_id,n.target,n.revision,n.alias,n.lineage_record_id,
                o.status,o.detail,n.received_ms,o.changed_ms
         FROM local_capture_notices n JOIN local_capture_notice_outcomes o USING(notice_id)
         WHERE n.target=?1 ORDER BY n.received_ms DESC,n.notice_id LIMIT ?2",
    )?;
    let rows = statement
        .query_map(params![target_name, limit as i64], |row| {
            Ok(NoticeStatus {
                id: row.get(0)?,
                operation: row.get(1)?,
                target: row.get(2)?,
                revision: row.get(3)?,
                alias: row.get(4)?,
                lineage: row.get(5)?,
                status: row.get(6)?,
                detail: row.get(7)?,
                received_ms: row.get(8)?,
                changed_ms: row.get(9)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}
