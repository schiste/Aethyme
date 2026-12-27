//! Entry exposure and external event projections.

use super::*;

pub(super) const ENTRY_PATH_EXPOSURE_SELECT: &str = "SELECT id, queue_entry_id, promotion_sha, paths_json, \
     created_at, state, resolved_at, resolution_kind, resolution_sha, resolution_evidence \
     FROM entry_path_exposures";

pub(super) const EXTERNAL_EVENT_SELECT: &str = "SELECT id, provider, provider_event_id, event_type, \
     repository, target_branch, pr_number, commit_sha, occurred_at, verification_method, \
     verified_at, normalized_digest, status, session_id, queue_entry_id, advisory_id, \
     received_at, reconciled_at, reconciliation_kind, reconciliation_reason_digest \
     FROM external_coordination_events";

pub(super) fn entry_path_exposure_from_row(
    row: &rusqlite::Row<'_>,
) -> RowResult<EntryPathExposure> {
    let id = row.get(0)?;
    let paths_json: String = row.get(3)?;
    let state: String = row.get(5)?;
    let resolution_kind: Option<String> = row.get(7)?;
    Ok((|| {
        Ok(EntryPathExposure {
            id,
            queue_entry_id: row.get(1)?,
            promotion_sha: row.get(2)?,
            paths: serde_json::from_str(&paths_json).map_err(|source| {
                BrokerError::InvalidEntryExposureJson {
                    id,
                    field: "paths_json",
                    source,
                }
            })?,
            created_at: row.get(4)?,
            state: EntryExposureState::parse(&state)?,
            resolved_at: row.get(6)?,
            resolution_kind: resolution_kind
                .as_deref()
                .map(EntryExposureResolutionKind::parse)
                .transpose()?,
            resolution_sha: row.get(8)?,
            resolution_evidence: row.get(9)?,
        })
    })())
}

pub(super) fn external_event_from_row(row: &rusqlite::Row<'_>) -> RowResult<ExternalEventRecord> {
    let provider = row.get::<_, String>(1)?;
    let verification_method = row.get::<_, String>(9)?;
    let status = row.get::<_, String>(12)?;
    Ok((|| {
        Ok(ExternalEventRecord {
            id: row.get(0)?,
            provider: crate::ExternalEventProvider::parse(&provider)?,
            provider_event_id: row.get(2)?,
            event_type: row.get(3)?,
            repository: row.get(4)?,
            target_branch: row.get(5)?,
            pr_number: row.get(6)?,
            commit_sha: row.get(7)?,
            occurred_at: row.get(8)?,
            verification_method: crate::ExternalVerificationMethod::parse(&verification_method)?,
            verified_at: row.get(10)?,
            normalized_digest: row.get(11)?,
            status: ExternalEventStatus::parse(&status)?,
            session_id: row.get(13)?,
            queue_entry_id: row.get(14)?,
            advisory_id: row.get(15)?,
            received_at: row.get(16)?,
            reconciled_at: row.get(17)?,
            reconciliation_kind: row.get(18)?,
            reconciliation_reason_digest: row.get(19)?,
        })
    })())
}
