//! Fields and rows of a replayed state.

use super::*;

pub(super) fn text_field<'a>(
    object: &'a Object,
    field: &'static str,
) -> Result<&'a str, IdentityStoreError> {
    match object.get(field) {
        Some(CanonicalValue::String(value)) => Ok(value),
        _ => Err(IdentityStoreError::Corrupt(format!(
            "source change field {field} must be a string"
        ))),
    }
}

pub(super) fn id_fields(
    object: &Object,
    field: &'static str,
) -> Result<Vec<FileId>, IdentityStoreError> {
    let Some(CanonicalValue::Array(values)) = object.get(field) else {
        return Err(IdentityStoreError::Corrupt(format!(
            "source change field {field} must be an array"
        )));
    };
    values
        .iter()
        .map(|value| match value {
            CanonicalValue::String(text) => {
                FileId::parse(text).map_err(|error| IdentityStoreError::Corrupt(error.to_string()))
            }
            _ => Err(IdentityStoreError::Corrupt(format!(
                "source change field {field} contains a non-string ID"
            ))),
        })
        .collect()
}

pub(super) fn unique_state<'a>(
    replay: &'a ReplayIndex,
    snapshot: &SourceSnapshotId,
) -> Result<&'a SnapshotState, IdentityStoreError> {
    if replay.conflicts.contains(snapshot) {
        return Err(IdentityStoreError::UnknownSnapshot {
            snapshot: snapshot.as_str().into(),
            reason: IdentityStateUnknownReason::CompetingHistories,
        });
    }
    replay
        .states
        .get(snapshot)
        .ok_or_else(|| IdentityStoreError::UnknownSnapshot {
            snapshot: snapshot.as_str().into(),
            reason: if replay.blocked_by_unretained.contains(snapshot) {
                IdentityStateUnknownReason::HistoryDependsOnUnretainedCapture
            } else {
                IdentityStateUnknownReason::NoValidatedHistory
            },
        })
}

pub(super) fn identity_proof_artifacts(
    replay: &ReplayIndex,
    base_state: &ResolvedProjectFileIdentityState,
    current_record_id: &RecordId,
    current_object_digest: ObjectDigest,
    current_brief_digest: Option<ObjectDigest>,
) -> Result<(BTreeSet<RecordId>, BTreeSet<ObjectDigest>), IdentityStoreError> {
    let mut revision_ids = provenance_ids(base_state.provenance());
    revision_ids.insert(current_record_id.clone());
    let mut object_digests = BTreeSet::new();
    for revision_id in &revision_ids {
        if revision_id == current_record_id {
            object_digests.insert(current_object_digest);
            object_digests.extend(current_brief_digest);
            continue;
        }
        let row = replay.rows.get(revision_id).ok_or_else(|| {
            IdentityStoreError::Corrupt(format!(
                "validated base provenance names missing revision {}",
                revision_id.as_str()
            ))
        })?;
        object_digests.insert(row.object_digest);
        object_digests.extend(row.brief_object_digest);
    }
    Ok((revision_ids, object_digests))
}
