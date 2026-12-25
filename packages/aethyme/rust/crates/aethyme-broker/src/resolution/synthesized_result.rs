//! Reading a settled synthesized result.

use super::*;

/// Read a settled synthesized result as an unverified candidate. This reloads
/// the charge, request, bounded manifest, every retained input object, and the
/// canonical result record; caller-held data cannot retarget the candidate.
pub fn read_synthesized_attempt_result(
    store: &mut CollaborationStore,
    repo: &Path,
    token: &str,
    session_label: &str,
) -> Result<UnverifiedSynthesis, ResolutionError> {
    let _archive = crate::collaboration_gc::archive_use(store)
        .map_err(|error| invalid(format!("archive retention: {error}")))?;
    let _response = crate::collaboration_sensitive::response_use(store)
        .map_err(|error| invalid(format!("response access: {error}")))?;
    let status = attempt_status(store, token, session_label)?;
    if status.state != ResolutionAttemptState::Settled
        || status.outcome.as_deref() != Some("synthesized")
        || status.response_sha256.is_none()
    {
        return Err(invalid("attempt is not a settled synthesized result"));
    }
    if status.request_sha256 != status.request.object.hex() {
        return Err(ResolutionError::RecordMismatch {
            record: status.request.id.as_str().to_string(),
            detail: "charged request object digest changed".into(),
        });
    }
    let request = load_request_bounded(
        store,
        repo,
        &status.request,
        request_record_limit(status.limits)?,
    )?;
    verify_attempt_inputs(&status, &request)?;
    let input_manifest = load_attempt_manifest(store, &status, &request)?;
    verify_manifest_objects(store, &status, &input_manifest)?;
    let group_record = status
        .result
        .clone()
        .ok_or_else(|| invalid("synthesized attempt has no result record"))?;
    let bytes = collaboration_archive::read_object_bounded(
        store,
        &group_record.object,
        MAX_DOCUMENT_BYTES,
    )?;
    let group = Record::decode(&bytes, &[&SYNTHESIZED_GROUP_SCHEMA])
        .map_err(|error| invalid(format!("synthesized group record: {error}")))?;
    if group.id() != group_record.id || group.canonical_bytes() != bytes {
        return Err(ResolutionError::Archive(ArchiveError::CorruptObject {
            digest: group_record.object.hex(),
        }));
    }
    validate_synthesized_group_shape(&group, &status, &request)?;

    let text_field = |name: &str| match group.get(name) {
        Some(Value::String(value)) => Ok(value.clone()),
        _ => Err(ResolutionError::RecordMismatch {
            record: group_record.id.as_str().to_string(),
            detail: format!("synthesized group field {name} is missing"),
        }),
    };
    let subject_text = text_field("candidate")?;
    let subject = SourceSnapshotId::parse(&subject_text)
        .map_err(|_| invalid("synthesized candidate snapshot id is malformed"))?;
    let commit_text = text_field("candidate_commit")?;
    let commit = CommitOid::parse(&commit_text)?;
    let snapshot = collaboration_archive::snapshot_of_commit(repo, &commit)?;
    if snapshot.id() != subject {
        return Err(ResolutionError::RecordMismatch {
            record: group_record.id.as_str().to_string(),
            detail: "synthesized candidate subject does not match its commit".into(),
        });
    }
    collaboration_archive::retained(store, &subject)?
        .ok_or_else(|| invalid("synthesized candidate snapshot is not retained"))?;
    let tree = collaboration_archive::raw_commit_tree(repo, &commit)?;
    let mut inputs: Vec<&GroupMember> = request.contents.iter().collect();
    for member in &request.members {
        if !inputs
            .iter()
            .any(|existing| existing.lineage == member.lineage)
        {
            inputs.push(member);
        }
    }
    let candidate = Candidate {
        subject,
        tree,
        commit,
        baseline: request.baseline.commit.clone(),
        baseline_source: COMPOSER_BASELINE_SOURCE,
        inputs: inputs
            .iter()
            .map(|member| CandidateInput {
                base: member.base_commit.clone(),
                result: member.result_commit.clone(),
                base_snapshot: Some(member.base.clone()),
                result_snapshot: Some(member.result.clone()),
            })
            .collect(),
        producer: Producer::Resolver {
            profile: SYNTHESIS_PROFILE.to_string(),
        },
        mode: CompositionMode::Synthesized,
    };
    Ok(UnverifiedSynthesis {
        status,
        request,
        candidate,
        group_record,
        input_manifest,
    })
}

/// Resolve a group only through the exact settled ledger row that binds both
/// its request and result record references.
pub(crate) fn read_synthesized_attempt_result_for_refs(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &RecordRef,
    result: &RecordRef,
) -> Result<UnverifiedSynthesis, ResolutionError> {
    let count: i64 = store.read_connection().query_row(
        "SELECT count(*) FROM resolution_attempts
         WHERE async_state='settled' AND outcome='synthesized'
           AND request_record_id=?1 AND request_sha256=?2
           AND result_record_id=?3 AND result_sha256=?4
           AND async_token IS NOT NULL AND session_label IS NOT NULL",
        rusqlite::params![
            request.id.as_str(),
            request.object.hex(),
            result.id.as_str(),
            result.object.hex(),
        ],
        |row| row.get(0),
    )?;
    if count != 1 {
        return Err(invalid(
            "synthesized result is not bound to one settled request attempt",
        ));
    }
    let (token, session_label): (String, String) = store.read_connection().query_row(
        "SELECT async_token, session_label FROM resolution_attempts
         WHERE async_state='settled' AND outcome='synthesized'
           AND request_record_id=?1 AND request_sha256=?2
           AND result_record_id=?3 AND result_sha256=?4
           AND async_token IS NOT NULL AND session_label IS NOT NULL",
        rusqlite::params![
            request.id.as_str(),
            request.object.hex(),
            result.id.as_str(),
            result.object.hex(),
        ],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let synthesis = read_synthesized_attempt_result(store, repo, &token, &session_label)?;
    if synthesis.status.request != *request || synthesis.group_record != *result {
        return Err(invalid("synthesized result references changed during read"));
    }
    Ok(synthesis)
}

pub(super) fn historical_synthesis_trigger_is_valid(
    trigger: &Trigger,
    accumulator: &SourceSnapshotId,
) -> bool {
    match trigger {
        Trigger::Conflict(conflicts) => !conflicts.is_empty(),
        Trigger::FailedChecks { candidate, checks } => {
            !checks.is_empty() && candidate == accumulator
        }
    }
}
