//! Loading a stored association.

use super::*;

pub(super) fn load_association_row(
    store: &CollaborationStore,
    expected_record_id: &RecordId,
) -> Result<StoredAssociation, Failure> {
    if store.schema_version() < 31 {
        return Err(Failure::refused(
            "association_schema_unavailable",
            "the local project store does not contain project association records",
            "upgrade the local store before resolving or revoking this association",
        ));
    }
    type Row = (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        i64,
        Option<i64>,
    );
    let row: Option<Row> = store
        .read_connection()
        .query_row(
            "SELECT association_object_sha256,local_project_key,local_project_id,peer_project_id,
                    local_descriptor_record_id,peer_descriptor_record_id,peer_project_key,
                    status,confirmed_ms,revoked_ms
             FROM local_project_associations WHERE association_record_id=?1",
            [expected_record_id.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                ))
            },
        )
        .optional()
        .map_err(sqlite)?;
    let Some((
        digest_text,
        local_key,
        local_id_text,
        peer_id_text,
        local_descriptor_text,
        peer_descriptor_text,
        peer_key,
        status,
        confirmed_ms,
        revoked_ms,
    )) = row
    else {
        return Err(Failure::refused(
            "association_missing",
            format!(
                "association {} is not persisted in this local project store",
                expected_record_id
            ),
            "confirm the exact proposal in the invoking project before resolving it",
        ));
    };
    if confirmed_ms < 0
        || (status == "confirmed" && revoked_ms.is_some())
        || (status == "revoked" && revoked_ms.is_none_or(|time| time < confirmed_ms))
        || !matches!(status.as_str(), "confirmed" | "revoked")
    {
        return Err(Failure::domain(
            "association_corrupt",
            "association status timestamps are inconsistent".into(),
        ));
    }
    let digest = archive::parse_digest(&digest_text).ok_or_else(|| {
        Failure::domain(
            "association_corrupt",
            "association object digest is malformed".into(),
        )
    })?;
    let bytes = archive::read_object_bounded(store, &digest, MAX_PROJECT_ASSOCIATION_BYTES)
        .map_err(|error| Failure::domain("association_corrupt", error.to_string()))?;
    let (descriptor, observed_record_id) = ProjectAssociationDescriptor::from_record(&bytes)
        .map_err(|error| Failure::domain("association_corrupt", error.to_string()))?;
    if observed_record_id != *expected_record_id
        || descriptor.local_project_key() != local_key
        || descriptor.local_project_id().as_str() != local_id_text
        || descriptor.peer_project_id().as_str() != peer_id_text
        || descriptor.local_descriptor_record_id().as_str() != local_descriptor_text
        || descriptor.peer_descriptor_record_id().as_str() != peer_descriptor_text
        || descriptor.peer_project_key() != peer_key
    {
        return Err(Failure::domain(
            "association_corrupt",
            "canonical association object differs from its indexed local row".into(),
        ));
    }
    let pair_count: i64 = store
        .read_connection()
        .query_row(
            "SELECT count(*) FROM local_project_associations
             WHERE status='confirmed' AND (
                 (local_project_id=?1 AND peer_project_id=?2) OR
                 (local_project_id=?2 AND peer_project_id=?1))",
            rusqlite::params![local_id_text, peer_id_text],
            |row| row.get(0),
        )
        .map_err(sqlite)?;
    if status == "confirmed" && pair_count != 1 {
        return Err(Failure::domain(
            "association_ambiguous",
            "the local store has duplicate active rows for this unordered project pair".into(),
        ));
    }
    if status == "revoked" && pair_count > 1 {
        return Err(Failure::domain(
            "association_ambiguous",
            "the local store has duplicate active rows for this unordered project pair".into(),
        ));
    }
    Ok(StoredAssociation { descriptor, status })
}
