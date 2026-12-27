//! Checking a specification against the current revision.

use super::*;

pub(super) fn current(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    revision: &RecordId,
) -> Result<(), SnapshotError> {
    let r = target::load_revision(store, revision)?;
    let state = target::status(store, owner.target())?;
    if r.target != owner.target()
        || r.issuer != owner.issuer()
        || state.revision.as_ref() != Some(revision)
    {
        return Err(SnapshotError::Stale);
    }
    Ok(())
}

fn current_under_response(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    revision: &RecordId,
    response: &crate::collaboration_sensitive::ResponseUse,
) -> Result<(), SnapshotError> {
    let r = target::load_revision_under_response(store, revision, response)?;
    let state = target::status(store, owner.target())?;
    if r.target != owner.target()
        || r.issuer != owner.issuer()
        || state.revision.as_ref() != Some(revision)
    {
        return Err(SnapshotError::Stale);
    }
    Ok(())
}

/// Freeze and retain every declared input. This creates no execution permission,
/// successful result or acceptance evidence. Old descriptors remain readable.
pub fn freeze(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    revision: &RecordId,
    spec: ExecutionSpec,
) -> Result<ExecutionSnapshot, SnapshotError> {
    freeze_bounded(store, owner, revision, spec, MAX_INPUT_BYTES)
}

pub(super) fn freeze_bounded(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    revision: &RecordId,
    spec: ExecutionSpec,
    materialized_limit: u64,
) -> Result<ExecutionSnapshot, SnapshotError> {
    let inputs = validate(&spec)?;
    let archive_guard = crate::collaboration_gc::archive_use(store)?;
    let response_guard = crate::collaboration_sensitive::response_use(store)?;
    let authority_guard = target::authorize(store, owner)?;
    let permit = target::ArtifactRetentionPermit::new(
        store,
        owner,
        &archive_guard,
        &response_guard,
        &authority_guard,
    )?;
    current_under_response(store, owner, revision, &response_guard)?;
    let mut total = 0u64;
    for id in &inputs {
        inspect(store, id, &mut total)?;
    }
    inspect_roles(store, &spec, materialized_limit)?;
    let record = record(revision, &spec)?;
    let bytes = record.canonical_bytes();
    if bytes.len() > 1024 * 1024 {
        return Err(SnapshotError::Limit);
    }
    let digest = archive::put_object(store, &bytes)?;
    // Pin under one retained revision and the same archive lock as reclamation.
    target::retain_artifacts_under_guards(store, revision, &inputs, &[digest], &permit)?;
    Ok(ExecutionSnapshot {
        reference: SnapshotRef {
            id: record.id(),
            object: digest,
        },
        target_revision: revision.clone(),
        spec,
    })
}
