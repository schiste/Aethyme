//! The recipe and conflict binding a synthesis starts from.

use super::*;

/// Re-read an attached result through the exact settled ledger binding and
/// prove that it contains every selected lineage exactly once. Conflict
/// requests that only contain an applied prefix remain unattached until a
/// separate full-tail recomposition exists.
pub(super) fn recipe_json_for_wave(
    store: &CollaborationStore,
    wave: &Wave,
) -> Result<Option<serde_json::Value>, WaveError> {
    let Some(object) = wave.recipe_object else {
        return Ok(None);
    };
    let bytes = archive::read_object_bounded(store, &object, COMPOSITION_SOURCE_MAX_BYTES)?;
    let record = Record::decode(&bytes, &[&composer::COMPOSITION_RECIPE_SCHEMA])
        .map_err(|error| WaveError::Invalid(format!("composition recipe: {error}")))?;
    if record.canonical_bytes() != bytes {
        return Err(WaveError::Invalid("composition recipe digest".into()));
    }
    let recipe = composer::read_recipe(
        store,
        &composer::RecipeRef {
            id: record.id(),
            object,
        },
    )?;
    let value = serde_json::from_slice(&recipe.canonical_bytes())?;
    Ok(Some(value))
}

pub(super) fn seeded_recipe_record_ref(
    seeded: &serde_json::Value,
    field: &str,
) -> Result<resolution::RecordRef, WaveError> {
    let reference = seeded
        .get(field)
        .ok_or_else(|| WaveError::Invalid(format!("seeded recipe {field} reference")))?;
    let id_text = reference["record_id"]
        .as_str()
        .ok_or_else(|| WaveError::Invalid(format!("seeded recipe {field} record id")))?;
    let object_text = reference["object_sha256"]
        .as_str()
        .ok_or_else(|| WaveError::Invalid(format!("seeded recipe {field} object digest")))?;
    let id = id(id_text)?;
    let object = object(object_text)?;
    if id.as_str() != id_text || object.hex() != object_text {
        return Err(WaveError::Invalid(format!(
            "seeded recipe {field} reference encoding"
        )));
    }
    Ok(resolution::RecordRef { id, object })
}

pub(super) fn seeded_conflict_binding_for_wave(
    store: &mut CollaborationStore,
    repo: &Path,
    wave: &Wave,
    request_ref: &resolution::RecordRef,
    result_ref: &resolution::RecordRef,
    synthesis: &resolution::UnverifiedSynthesis,
    recipe: Option<&serde_json::Value>,
) -> Result<Option<CurrentConflictRequestBinding>, WaveError> {
    let Some(seeded) = recipe.and_then(|recipe| recipe.get("seeded_conflict")) else {
        return Ok(None);
    };
    if wave.phase != WavePhase::Verifying
        || wave.resolution_result.as_ref() != Some(result_ref)
        || wave.composition_source.is_none()
    {
        return Err(WaveError::Invalid(
            "seeded recipe is not attached to a verifying result wave".into(),
        ));
    }
    let original_request = seeded_recipe_record_ref(seeded, "resolution_request")?;
    let original_source = seeded_recipe_record_ref(seeded, "composition_source")?;
    if original_request != *request_ref {
        return Err(WaveError::Invalid(
            "seeded recipe request differs from the wave request".into(),
        ));
    }
    let binding =
        read_retained_conflict_request_binding(store, repo, &original_request, &original_source)?;
    if binding.plan_payload.wave != wave.id.as_str()
        || binding.plan_payload.revision != wave.spec.revision
        || binding.plan_payload.selected != wave.spec.selected
        || wave
            .candidate_snapshot
            .as_ref()
            .map(SourceSnapshotId::as_str)
            != recipe.and_then(|recipe| recipe["candidate"].as_str())
        || wave.candidate_commit.as_ref().map(CommitOid::as_str)
            != recipe.and_then(|recipe| recipe["candidate_commit"].as_str())
        || recipe.and_then(|recipe| recipe["profile"].as_str())
            != Some(composer::PROVISIONAL_TEXT_PROFILE)
    {
        return Err(WaveError::Invalid(
            "seeded recipe candidate or frozen selection differs from the current wave".into(),
        ));
    }
    let expected = composer::expected_seeded_conflict_metadata(
        &binding,
        result_ref,
        &synthesis.request,
        &synthesis.candidate,
        &synthesis.input_manifest.sha256,
    );
    let expected: serde_json::Value = serde_json::from_slice(&expected.to_canonical_bytes())?;
    if seeded != &expected {
        return Err(WaveError::Invalid(
            "seeded recipe does not match its exact request, result, prefix and suffix".into(),
        ));
    }
    Ok(Some(binding))
}

pub(super) fn conflict_group_member_matches(
    member: &resolution::GroupMember,
    entry: &ConflictOrderPayload,
) -> bool {
    member.id == entry.id
        && member.lineage.as_str() == entry.lineage
        && member.base.as_str() == entry.base_snapshot
        && member.result.as_str() == entry.result_snapshot
        && member.base_commit.as_str() == entry.base_commit
        && member.result_commit.as_str() == entry.result_commit
}
