//! Revalidating a retained synthesized result.

use super::*;

/// Revalidate the immutable synthesis ledger and its complete archived input
/// closure for historical baseline provenance. This deliberately omits Git
/// tree inspection and does not return a candidate accepted for execution;
/// the completion reader must bind the subject/commit and selected lineages
/// to the exact historical completion separately.
pub(crate) fn read_retained_synthesized_result_for_refs(
    store: &CollaborationStore,
    request_ref: &RecordRef,
    result_ref: &RecordRef,
) -> Result<RetainedSynthesisProof, ResolutionError> {
    let _archive = crate::collaboration_gc::archive_use(store)
        .map_err(|error| invalid(format!("archive retention: {error}")))?;
    let _response = crate::collaboration_sensitive::response_use(store)
        .map_err(|error| invalid(format!("response access: {error}")))?;
    let (token, session_label): (String, String) = {
        let connection = store.read_connection();
        let count: i64 = connection.query_row(
            "SELECT count(*) FROM resolution_attempts
             WHERE async_state='settled' AND outcome='synthesized'
               AND request_record_id=?1 AND request_sha256=?2
               AND result_record_id=?3 AND result_sha256=?4
               AND async_token IS NOT NULL AND session_label IS NOT NULL",
            rusqlite::params![
                request_ref.id.as_str(),
                request_ref.object.hex(),
                result_ref.id.as_str(),
                result_ref.object.hex(),
            ],
            |row| row.get(0),
        )?;
        if count != 1 {
            return Err(invalid(
                "historical synthesis is not bound to one settled request attempt",
            ));
        }
        connection.query_row(
            "SELECT async_token,session_label FROM resolution_attempts
             WHERE async_state='settled' AND outcome='synthesized'
               AND request_record_id=?1 AND request_sha256=?2
               AND result_record_id=?3 AND result_sha256=?4
               AND async_token IS NOT NULL AND session_label IS NOT NULL",
            rusqlite::params![
                request_ref.id.as_str(),
                request_ref.object.hex(),
                result_ref.id.as_str(),
                result_ref.object.hex(),
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
    };
    let status = attempt_status(store, &token, &session_label)?;
    if status.state != ResolutionAttemptState::Settled
        || status.outcome.as_deref() != Some("synthesized")
        || status.response_sha256.is_none()
        || status.request != *request_ref
        || status.result.as_ref() != Some(result_ref)
        || status.request_sha256 != request_ref.object.hex()
    {
        return Err(invalid("historical synthesis ledger binding changed"));
    }

    let request_bytes = collaboration_archive::read_object_bounded(
        store,
        &request_ref.object,
        request_record_limit(status.limits)?,
    )?;
    let request = load_request_from_bytes(store, None, request_ref, &request_bytes)?;
    verify_attempt_inputs(&status, &request)?;
    if request.record() != request_ref
        || !historical_synthesis_trigger_is_valid(
            request.trigger(),
            &request.accumulator().snapshot_id,
        )
    {
        return Err(invalid("historical synthesis request identity or trigger"));
    }
    let input_manifest = load_attempt_manifest(store, &status, &request)?;
    verify_manifest_objects(store, &status, &input_manifest)?;

    let group_bytes =
        collaboration_archive::read_object_bounded(store, &result_ref.object, MAX_DOCUMENT_BYTES)?;
    let group = Record::decode(&group_bytes, &[&SYNTHESIZED_GROUP_SCHEMA])
        .map_err(|error| invalid(format!("synthesized group record: {error}")))?;
    if group.id() != result_ref.id || group.canonical_bytes() != group_bytes {
        return Err(ResolutionError::Archive(ArchiveError::CorruptObject {
            digest: result_ref.object.hex(),
        }));
    }
    validate_synthesized_group_shape(&group, &status, &request)?;
    let subject_text = match group.get("candidate") {
        Some(Value::String(value)) => value,
        _ => return Err(invalid("historical synthesized candidate subject")),
    };
    let candidate_subject = SourceSnapshotId::parse(subject_text)
        .map_err(|_| invalid("historical synthesized candidate subject"))?;
    let candidate_commit = match group.get("candidate_commit") {
        Some(Value::String(value)) => CommitOid::parse(value)?,
        _ => return Err(invalid("historical synthesized candidate commit")),
    };
    collaboration_archive::retained(store, &candidate_subject)?
        .ok_or_else(|| invalid("historical synthesized candidate is not retained"))?;

    Ok(RetainedSynthesisProof {
        status,
        request,
        group_record: result_ref.clone(),
        candidate_subject,
        candidate_commit,
        input_manifest,
    })
}

/// Read the exact synthesized result settled for one request and async token.
/// The result reference comes from the immutable ledger row; caller-provided
/// token/request data can only select that row, never retarget its group.
pub(crate) fn read_synthesized_attempt_result_for_token_request(
    store: &mut CollaborationStore,
    repo: &Path,
    token: &str,
    request: &RecordRef,
) -> Result<UnverifiedSynthesis, ResolutionError> {
    let result_count: i64 = store.read_connection().query_row(
        "SELECT count(*) FROM resolution_attempts
         WHERE async_token=?1 AND request_record_id=?2 AND request_sha256=?3
           AND async_state='settled' AND outcome='synthesized'
           AND result_record_id IS NOT NULL AND result_sha256 IS NOT NULL
           AND session_label IS NOT NULL",
        rusqlite::params![token, request.id.as_str(), request.object.hex()],
        |row| row.get(0),
    )?;
    if result_count != 1 {
        return Err(invalid(
            "token and request do not identify one settled synthesized result",
        ));
    }
    let (result_id, result_sha256): (String, String) = store.read_connection().query_row(
        "SELECT result_record_id,result_sha256 FROM resolution_attempts
         WHERE async_token=?1 AND request_record_id=?2 AND request_sha256=?3
           AND async_state='settled' AND outcome='synthesized'
           AND result_record_id IS NOT NULL AND result_sha256 IS NOT NULL
           AND session_label IS NOT NULL",
        rusqlite::params![token, request.id.as_str(), request.object.hex()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let result = RecordRef {
        id: RecordId::parse(&result_id).map_err(|_| invalid("result record id is malformed"))?,
        object: ObjectDigest::from_bytes(parse_digest_hex(&result_sha256)?),
    };
    let synthesis = read_synthesized_attempt_result_for_refs(store, repo, request, &result)?;
    if synthesis.status.token != token || synthesis.status.request != *request {
        return Err(invalid(
            "settled result token or request changed during read",
        ));
    }
    Ok(synthesis)
}

pub(super) fn verify_manifest_objects(
    store: &CollaborationStore,
    status: &ResolutionAttemptStatus,
    manifest: &ResolutionInputManifest,
) -> Result<(), ResolutionError> {
    let max_file_bytes = usize::try_from(status.limits.max_file_bytes)
        .map_err(|_| invalid("stored input file byte limit"))?;
    let mut seen = BTreeSet::new();
    for entry in &manifest.entries {
        let Some(digest_text) = entry.sha256.as_deref() else {
            if entry.kind.is_some() || entry.bytes != 0 {
                return Err(invalid("absent input entry has file metadata"));
            }
            continue;
        };
        let digest = ObjectDigest::from_bytes(parse_digest_hex(digest_text)?);
        if !seen.insert(digest.raw()) {
            continue;
        }
        let bytes = collaboration_archive::read_object_bounded(store, &digest, max_file_bytes)?;
        if bytes.len() as u64 != entry.bytes || ObjectDigest::of(&bytes) != digest {
            return Err(invalid("resolution input manifest object changed"));
        }
    }
    Ok(())
}
