//! The bootstrap transition and its files.

use super::*;

pub(super) fn source_file_bytes(
    store: &CollaborationStore,
    snapshot: &SourceSnapshot,
    path: &[u8],
    limit: usize,
) -> Result<Vec<u8>, IdentityStoreError> {
    let entry = snapshot
        .entries()
        .iter()
        .find(|entry| entry.path() == path)
        .ok_or_else(|| {
            IdentityStoreError::Corrupt(format!(
                "retained binding snapshot does not contain {}",
                String::from_utf8_lossy(path)
            ))
        })?;
    if !matches!(entry.kind(), EntryKind::Regular | EntryKind::Executable) {
        return Err(IdentityStoreError::Corrupt(format!(
            "retained binding path {} is not a regular file",
            String::from_utf8_lossy(path)
        )));
    }
    let digest = ObjectDigest::from_bytes(*entry.content_sha256());
    archive::read_object_bounded(store, &digest, limit).map_err(Into::into)
}

pub(crate) fn bootstrap_transition_sha256(
    project_id: &ProjectId,
    descriptor_record_id: &RecordId,
    anchor_snapshot: &SourceSnapshotId,
    bootstrap_snapshot: &SourceSnapshotId,
    bootstrap_commit: &CommitOid,
    transition: &FileIdentityTransition,
) -> String {
    let changes = transition
        .changes()
        .iter()
        .map(|change| change.to_value())
        .collect();
    let bytes = CanonicalValue::Object(
        Object::new(vec![
            (
                "domain".into(),
                CanonicalValue::String("aethyme project binding bootstrap v0".into()),
            ),
            (
                "project_id".into(),
                CanonicalValue::String(project_id.as_str().into()),
            ),
            (
                "descriptor_record_id".into(),
                CanonicalValue::String(descriptor_record_id.as_str().into()),
            ),
            (
                "anchor_snapshot".into(),
                CanonicalValue::String(anchor_snapshot.as_str().into()),
            ),
            (
                "bootstrap_snapshot".into(),
                CanonicalValue::String(bootstrap_snapshot.as_str().into()),
            ),
            (
                "bootstrap_commit".into(),
                CanonicalValue::String(bootstrap_commit.as_str().into()),
            ),
            ("changes".into(), CanonicalValue::Array(changes)),
        ])
        .expect("bootstrap digest fields are unique"),
    )
    .to_canonical_bytes();
    ObjectDigest::of(&bytes).hex()
}

pub(super) fn validate_identity_file_rows(
    store: &CollaborationStore,
    snapshot: &SourceSnapshotId,
    expected_state: &ProjectFileIdentityState,
) -> Result<(), IdentityStoreError> {
    let mut statement = store.read_connection().prepare(
        "SELECT path,file_id,mode,content_sha256 FROM local_project_file_ids
         WHERE snapshot_id=?1 ORDER BY path",
    )?;
    let actual: Vec<_> = statement
        .query_map([snapshot.as_str()], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    let expected: Vec<_> = expected_state
        .files()
        .map(|file| {
            (
                file.path.clone(),
                file.file_id.as_str().to_string(),
                file.kind.git_mode().to_string(),
                ObjectDigest::from_bytes(file.content_sha256).hex(),
            )
        })
        .collect();
    if actual != expected {
        return Err(IdentityStoreError::Corrupt(format!(
            "stored FileId rows differ from the validated snapshot {}",
            snapshot.as_str()
        )));
    }
    Ok(())
}
