//! Resolving a mapping within a binding.

use super::*;

/// Resolve an advisory claim against one local binding and exactly the seven
/// canonical records in its reference closure: mapping evidence, two
/// observations, two symbol references and two independent origins.
pub(super) fn resolve_within_binding(
    local_binding: &CloneSnapshotBinding,
    claim_bytes: &[u8],
    evidence_bytes: &[&[u8]],
) -> MappingResolution {
    let claim = match decode_symbol_identity_record(claim_bytes) {
        Ok(record) if record.schema() == SYMBOL_MAPPING_CLAIM_SCHEMA_NAME => record,
        _ => return MappingResolution::Unknown("invalid_or_non_claim_record"),
    };
    if !matches!(claim.state("state"), StateReading::Known("proposed")) {
        return MappingResolution::Unknown("claim_not_proposed");
    }
    let Some(binding_id) = record_id(&claim, "binding") else {
        return MappingResolution::Unknown("invalid_binding_reference");
    };
    if evidence_bytes.len() > 7 {
        return MappingResolution::Unknown("evidence_set_not_exact");
    }
    let mut records = BTreeMap::new();
    for bytes in evidence_bytes {
        let record = match decode_symbol_identity_record(bytes) {
            Ok(record) => record,
            Err(_) => return MappingResolution::Unknown("invalid_evidence_record"),
        };
        let id = record.id();
        if records.insert(id, record).is_some() {
            return MappingResolution::Unknown("duplicate_evidence_record");
        }
    }
    let Some(binding) = records.get(&binding_id) else {
        return MappingResolution::Unknown("missing_binding_evidence");
    };
    if binding.schema() != EXPLICIT_SYMBOL_MAPPING_EVIDENCE_SCHEMA_NAME {
        return MappingResolution::Unknown("wrong_binding_schema");
    }

    let Some(left_observation_id) = record_id(&claim, "left_observation") else {
        return MappingResolution::Unknown("invalid_left_observation_reference");
    };
    let Some(right_observation_id) = record_id(&claim, "right_observation") else {
        return MappingResolution::Unknown("invalid_right_observation_reference");
    };
    let Some(left_symbol_id) = record_id(binding, "left_symbol_ref") else {
        return MappingResolution::Unknown("invalid_left_symbol_reference");
    };
    let Some(right_symbol_id) = record_id(binding, "right_symbol_ref") else {
        return MappingResolution::Unknown("invalid_right_symbol_reference");
    };
    let Some(left_origin_id) = record_id(binding, "left_origin") else {
        return MappingResolution::Unknown("invalid_left_origin_reference");
    };
    let Some(right_origin_id) = record_id(binding, "right_origin") else {
        return MappingResolution::Unknown("invalid_right_origin_reference");
    };

    let Some(left_observation) = records.get(&left_observation_id) else {
        return MappingResolution::Unknown("missing_left_observation");
    };
    let Some(right_observation) = records.get(&right_observation_id) else {
        return MappingResolution::Unknown("missing_right_observation");
    };
    let Some(left_symbol) = records.get(&left_symbol_id) else {
        return MappingResolution::Unknown("missing_left_symbol");
    };
    let Some(right_symbol) = records.get(&right_symbol_id) else {
        return MappingResolution::Unknown("missing_right_symbol");
    };
    let Some(left_origin) = records.get(&left_origin_id) else {
        return MappingResolution::Unknown("missing_left_origin");
    };
    let Some(right_origin) = records.get(&right_origin_id) else {
        return MappingResolution::Unknown("missing_right_origin");
    };

    if left_observation.schema() != OBSERVED_SYMBOL_REVISION_SCHEMA_NAME
        || right_observation.schema() != OBSERVED_SYMBOL_REVISION_SCHEMA_NAME
        || left_symbol.schema() != SYMBOL_REF_SCHEMA_NAME
        || right_symbol.schema() != SYMBOL_REF_SCHEMA_NAME
        || left_origin.schema() != SYMBOL_ORIGIN_EVIDENCE_SCHEMA_NAME
        || right_origin.schema() != SYMBOL_ORIGIN_EVIDENCE_SCHEMA_NAME
    {
        return MappingResolution::Unknown("wrong_referenced_record_schema");
    }
    if !claim_binding_matches_claim(
        &claim,
        &binding_id,
        &left_observation_id,
        &right_observation_id,
        binding,
        local_binding,
    ) {
        return MappingResolution::Unknown("binding_scope_mismatch");
    }

    let expected = [
        binding_id.clone(),
        left_observation_id.clone(),
        right_observation_id.clone(),
        left_symbol_id.clone(),
        right_symbol_id.clone(),
        left_origin_id.clone(),
        right_origin_id.clone(),
    ];
    let expected_set: BTreeSet<_> = expected.iter().cloned().collect();
    let claimed_origins = string_set(&claim, "evidence");
    let mut expected_origins = [left_origin_id.clone(), right_origin_id.clone()];
    expected_origins.sort();
    if expected_set.len() != 7
        || records.len() != 7
        || records.keys().cloned().collect::<BTreeSet<_>>() != expected_set
        || claimed_origins.as_deref() != Some(expected_origins.as_slice())
    {
        return MappingResolution::Unknown("evidence_set_not_exact");
    }

    let Some(left_clone) = record_id(binding, "left_clone_id") else {
        return MappingResolution::Unknown("invalid_left_clone_reference");
    };
    let Some(right_clone) = record_id(binding, "right_clone_id") else {
        return MappingResolution::Unknown("invalid_right_clone_reference");
    };
    let Some(profile) = record_id(binding, "profile") else {
        return MappingResolution::Unknown("invalid_profile_reference");
    };
    let Some(left_project) = project_id(binding, "left_project_id") else {
        return MappingResolution::Unknown("invalid_left_project_reference");
    };
    let Some(right_project) = project_id(binding, "right_project_id") else {
        return MappingResolution::Unknown("invalid_right_project_reference");
    };
    if record_id(binding, "association_record_id").as_ref()
        != Some(&local_binding.association_record_id)
        || left_project != local_binding.left_project_id
        || right_project != local_binding.right_project_id
        || left_clone != local_binding.left_clone_id
        || right_clone != local_binding.right_clone_id
        || text(binding, "left_source_snapshot")
            != Some(local_binding.left_source_snapshot.as_str())
        || text(binding, "right_source_snapshot")
            != Some(local_binding.right_source_snapshot.as_str())
        || profile != local_binding.profile
    {
        return MappingResolution::Unknown("captured_clone_binding_mismatch");
    }

    if !observation_matches(
        left_observation,
        &left_symbol_id,
        &left_origin_id,
        local_binding.left_source_snapshot.as_str(),
        &profile,
    ) || !observation_matches(
        right_observation,
        &right_symbol_id,
        &right_origin_id,
        local_binding.right_source_snapshot.as_str(),
        &profile,
    ) {
        return MappingResolution::Unknown("observation_binding_mismatch");
    }
    if !symbol_matches(
        left_symbol,
        &left_project,
        &left_clone,
        &local_binding.left_repo_component,
    ) || !symbol_matches(
        right_symbol,
        &right_project,
        &right_clone,
        &local_binding.right_repo_component,
    ) {
        return MappingResolution::Unknown("symbol_scope_mismatch");
    }
    if let Err(reason) = mapping_scope_compatibility(left_symbol, right_symbol) {
        return MappingResolution::Unknown(reason);
    }
    if !origin_matches(
        left_origin,
        &left_project,
        &left_clone,
        &left_symbol_id,
        &profile,
        left_observation,
    ) || !origin_matches(
        right_origin,
        &right_project,
        &right_clone,
        &right_symbol_id,
        &profile,
        right_observation,
    ) {
        return MappingResolution::Unknown("origin_binding_mismatch");
    }

    MappingResolution::EstablishedWithinBinding(EstablishedWithinBinding {
        binding_record: binding_id,
        left_symbol_ref: left_symbol_id,
        right_symbol_ref: right_symbol_id,
        left_observation: left_observation_id,
        right_observation: right_observation_id,
        left_origin: left_origin_id,
        right_origin: right_origin_id,
    })
}
