//! Reading one scoped input of an attempt.

use super::*;

/// Read one scoped file from the exact request attached to a live attempt.
/// The request is reloaded and its scope/protection is recomputed each time.
pub fn read_attempt_input(
    store: &mut CollaborationStore,
    repo: &Path,
    token: &str,
    session_label: &str,
    snapshot: &SourceSnapshotId,
    path: &str,
) -> Result<Option<ProposedFile>, ResolutionError> {
    let status = attempt_status(store, token, session_label)?;
    if status.state == ResolutionAttemptState::Settled {
        return Err(invalid("attempt inputs are closed after settlement"));
    }
    let request = load_request_bounded(
        store,
        repo,
        &status.request,
        request_record_limit(status.limits)?,
    )?;
    verify_attempt_inputs(&status, &request)?;
    let manifest = load_attempt_manifest(store, &status, &request)?;
    let Some(entry) = manifest
        .entries
        .iter()
        .find(|entry| entry.snapshot == *snapshot && entry.path == path)
    else {
        return Err(ResolutionError::OutOfScopeRead {
            snapshot: snapshot.to_string(),
            path: path.to_string(),
        });
    };
    let (Some(kind), Some(digest)) = (entry.kind, entry.sha256.as_deref()) else {
        return Ok(None);
    };
    let digest = ObjectDigest::from_bytes(parse_digest_hex(digest)?);
    let bytes = collaboration_archive::read_object_bounded(
        store,
        &digest,
        usize::try_from(status.limits.max_file_bytes)
            .map_err(|_| invalid("stored input file byte limit"))?,
    )?;
    if bytes.len() as u64 != entry.bytes {
        return Err(invalid(
            "resolution input changed size after manifest capture",
        ));
    }
    Ok(Some(ProposedFile { kind, bytes }))
}

pub(super) fn verify_attempt_inputs(
    status: &ResolutionAttemptStatus,
    request: &ResolutionRequest,
) -> Result<(), ResolutionError> {
    let found = resolution_input_digest(request, &status.request.object);
    if found != status.input_sha256 {
        return Err(ResolutionError::RecordMismatch {
            record: status.request.id.as_str().to_string(),
            detail: "the retained resolution inputs differ from the charged attempt".into(),
        });
    }
    Ok(())
}
