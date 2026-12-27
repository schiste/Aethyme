//! Loading and inspecting a prepared generation.

use super::*;

/// Read the journal. Reading a prepared record does not restore current trust.
/// Before acknowledgment the complete directory is revalidated, never repaired.
pub fn load_prepared(
    store: &CollaborationStore,
    generation: &RecordId,
) -> Result<PreparedGeneration, GenerationError> {
    let _archive = collaboration_gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let result = inspect_prepared(store, generation)?;
    let manifest = snapshot(store, &result.intent.source)?;
    verify_checkout(&result.root, &manifest, &result.mapping)?;
    Ok(result)
}

pub(super) fn inspect_prepared(
    store: &CollaborationStore,
    generation: &RecordId,
) -> Result<PreparedGeneration, GenerationError> {
    let _archive = collaboration_gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let row:Option<(Vec<u8>,String,String,Vec<u8>)>=store.read_connection().query_row(
        "SELECT g.body,g.state,r.id,r.body FROM local_generations g JOIN local_generation_receipts r ON r.id=g.prepared_receipt AND r.generation=g.id WHERE g.id=?1",
        [generation.as_str()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    let Some((body, state, receipt, prepared)) = row else {
        return Err(GenerationError::Missing);
    };
    if state != "prepared" {
        return Err(GenerationError::Incomplete);
    }
    let intent: IntentSpec = decode(&INTENT, generation, &body)?;
    let receipt = id(&receipt)?;
    let mapping: PreparedSpec = decode(&PREPARED, &receipt, &prepared)?;
    if mapping.profile != PROFILE
        || intent.profile != PROFILE
        || mapping.generation != generation.as_str()
        || mapping.source != intent.source
        || mapping.provider_commit != intent.accepted_commit
        || mapping.tree != intent.accepted_tree
    {
        return Err(invalid("prepared source mapping"));
    }
    check_generation_path(store, generation)?;
    let root = directory(store, generation).join("source");
    if archive::read_object(store, &ObjectDigest::of(&body))? != body
        || archive::read_object(store, &ObjectDigest::of(&prepared))? != prepared
    {
        return Err(invalid("retained generation records"));
    }

    Ok(PreparedGeneration {
        id: generation.clone(),
        intent,
        receipt,
        mapping,
        root,
    })
}

pub(super) fn verify_checkout(
    root: &Path,
    manifest: &SourceSnapshot,
    mapping: &PreparedSpec,
) -> Result<(), GenerationError> {
    if crate::composer::generation_metadata_digest(root)? != mapping.git_metadata {
        return Err(GenerationError::Incomplete);
    }
    crate::composer::verify_generation_checkout(
        root,
        manifest,
        &mapping.tree,
        &mapping.local_commit,
    )
    .map_err(|_| GenerationError::Incomplete)
}
