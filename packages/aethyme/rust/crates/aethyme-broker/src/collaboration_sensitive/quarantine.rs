//! Quarantining an incident.

use super::*;

/// Permanently quarantine one explicitly scoped project under its current
/// frozen authority epoch. The issuer string is an audit label only; local OS
/// ownership and the exact frozen witness provide the cooperative authority.
pub fn quarantine(
    store: &mut CollaborationStore,
    incident_id: &str,
    issuer_label: &str,
    expected_frozen_epoch: &str,
    reason_code: ReasonCode,
) -> Result<IncidentStatus, SensitiveError> {
    RecordId::parse(incident_id).map_err(|_| SensitiveError::Mismatch)?;
    if !valid_label(issuer_label) {
        return Err(SensitiveError::Invalid("issuer label".into()));
    }
    let witness = crate::local_authority::status(store)?;
    if witness.status != crate::local_authority::Status::Frozen
        || witness.epoch.as_str() != expected_frozen_epoch
    {
        return Err(SensitiveError::NotFrozen);
    }
    // Drain compliant in-flight archive and response operations before the
    // permanent marker is published. A caller retries if either lock is held.
    let Some(_archive) = crate::collaboration_gc::try_admin_exclusive(store)? else {
        return Err(SensitiveError::Busy);
    };
    let Some(_response) = try_response_exclusive(store)? else {
        return Err(SensitiveError::Busy);
    };
    // Recheck under the authority ingress lock after both content barriers.
    // This serializes marker publication with a concurrent resume.
    let _frozen = crate::local_authority::frozen_guard(store, &witness.epoch)?;
    let current_witness = crate::local_authority::status(store)?;
    if current_witness != witness {
        return Err(SensitiveError::NotFrozen);
    }
    let uid = operator_uid()?;
    let digest = request_digest(
        store.project().as_str(),
        incident_id,
        issuer_label,
        uid,
        expected_frozen_epoch,
        reason_code,
    );
    let marker = Marker {
        version: 1,
        project_key: store.project().as_str().to_string(),
        incident_id: incident_id.to_string(),
        issuer_label: issuer_label.to_string(),
        operator_uid: uid,
        authority_epoch: expected_frozen_epoch.to_string(),
        scope_kind: SCOPE_KIND.to_string(),
        scope_id: store.project().as_str().to_string(),
        reason_code,
        request_digest: digest.clone(),
        created_ms: now_ms(),
    };
    let marker = if let Some(existing) = read_marker(store)? {
        if existing.incident_id != marker.incident_id
            || existing.request_digest != marker.request_digest
            || existing.authority_epoch != marker.authority_epoch
            || existing.project_key != marker.project_key
        {
            return Err(SensitiveError::Mismatch);
        }
        let other_incidents: bool = store.read_connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM local_sensitive_incidents WHERE id<>?1)",
            [&existing.incident_id],
            |row| row.get(0),
        )?;
        if other_incidents {
            return Err(SensitiveError::Mismatch);
        }
        existing
    } else {
        let any_incident: bool = store.read_connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM local_sensitive_incidents)",
            [],
            |row| row.get(0),
        )?;
        if any_incident {
            return Err(SensitiveError::Mismatch);
        }
        crate::local_authority::verify_frozen_checkpoint(store, &witness)?;
        create_marker(store, &marker)?;
        marker
    };
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT OR IGNORE INTO local_sensitive_incidents
         (id,project_key,issuer_label,operator_uid,authority_epoch,scope_kind,scope_id,
          reason_code,request_digest,state,created_ms,updated_ms)
         VALUES (?1,?2,?3,?4,?5,'project',?2,?6,?7,'quarantined',?8,?8)",
        rusqlite::params![
            marker.incident_id,
            marker.project_key,
            marker.issuer_label,
            i64::from(marker.operator_uid),
            marker.authority_epoch,
            marker.reason_code.as_str(),
            marker.request_digest,
            marker.created_ms,
        ],
    )?;
    let row: (String, String, String) = tx.query_row(
        "SELECT project_key, authority_epoch, request_digest
         FROM local_sensitive_incidents WHERE id=?1",
        [&marker.incident_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if row.0 != marker.project_key
        || row.1 != marker.authority_epoch
        || row.2 != marker.request_digest
    {
        return Err(SensitiveError::Mismatch);
    }
    tx.execute(
        "INSERT OR IGNORE INTO local_sensitive_residuals
         (incident_id,code,relative_path,permanence)
         VALUES (?1,'legacy_binary_readers_and_process_memory','','unmanaged')",
        [&marker.incident_id],
    )?;
    tx.commit()?;
    status(store, &marker.incident_id)
}

pub(super) fn nonnegative_u64(
    row: &rusqlite::Row<'_>,
    column: usize,
    message: &'static str,
) -> rusqlite::Result<u64> {
    let value = row.get::<_, i64>(column)?;
    u64::try_from(value).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Integer,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                message,
            )),
        )
    })
}
