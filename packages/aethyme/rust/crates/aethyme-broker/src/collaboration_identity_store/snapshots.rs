//! Reading the snapshots of a replay.

use super::*;

pub(super) fn read_replay_snapshot(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    budget: &mut ReplayBudget,
) -> Result<SourceSnapshot, IdentityStoreError> {
    let digest = ObjectDigest::of_snapshot(id);
    let bytes = read_replay_object(
        store,
        &digest,
        MAX_SNAPSHOT_MANIFEST_BYTES,
        &mut budget.archive_bytes_remaining,
    )?;
    let snapshot = archive::parse_manifest(&bytes).ok_or_else(|| {
        IdentityStoreError::Corrupt("retained snapshot manifest is invalid".into())
    })?;
    if snapshot.id() != *id || snapshot.entries().len() > MAX_DESCRIPTOR_FILES {
        return Err(IdentityStoreError::Corrupt(
            "retained snapshot manifest does not match its bounded ID".into(),
        ));
    }
    Ok(snapshot)
}

pub(super) fn read_identity_base_ids_for_revision(
    connection: &rusqlite::Connection,
    revision_record_id: &RecordId,
) -> Result<BTreeSet<RecordId>, IdentityStoreError> {
    let mut statement = connection.prepare(
        "SELECT base_revision_record_id
         FROM contribution_revision_identity_bases
         WHERE revision_record_id=?1
         ORDER BY base_revision_record_id",
    )?;
    let raw = statement
        .query_map([revision_record_id.as_str()], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    raw.into_iter()
        .map(|text| {
            RecordId::parse(&text).map_err(|error| IdentityStoreError::Corrupt(error.to_string()))
        })
        .collect()
}

pub(super) fn read_retained_snapshot(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
) -> Result<SourceSnapshot, IdentityStoreError> {
    let digest = ObjectDigest::of_snapshot(id);
    let bytes = archive::read_object_bounded(store, &digest, MAX_SNAPSHOT_MANIFEST_BYTES)?;
    let snapshot = archive::parse_manifest(&bytes).ok_or_else(|| {
        IdentityStoreError::Corrupt("retained snapshot manifest is invalid".into())
    })?;
    if snapshot.id() != *id
        || snapshot.entries().len()
            > aethyme_contracts::experimental_v0::project_identity::MAX_DESCRIPTOR_FILES
    {
        return Err(IdentityStoreError::Corrupt(
            "retained snapshot manifest does not match its bounded ID".into(),
        ));
    }
    Ok(snapshot)
}
