//! Whether claims and observations match.

use super::*;

pub(super) fn claim_binding_matches_claim(
    claim: &Record,
    binding_id: &RecordId,
    left_observation: &RecordId,
    right_observation: &RecordId,
    binding: &Record,
    local_binding: &CloneSnapshotBinding,
) -> bool {
    record_id(claim, "binding").as_ref() == Some(binding_id)
        && record_id(binding, "left_observation").as_ref() == Some(left_observation)
        && record_id(binding, "right_observation").as_ref() == Some(right_observation)
        && text(binding, "authority") == Some(SYMBOL_MAPPING_AUTHORITY)
        && text(claim, "authority") == Some(SYMBOL_MAPPING_AUTHORITY)
        && record_id(binding, "association_record_id").as_ref()
            == Some(&local_binding.association_record_id)
        && project_id(binding, "left_project_id").as_ref() == Some(&local_binding.left_project_id)
        && project_id(binding, "right_project_id").as_ref() == Some(&local_binding.right_project_id)
}

pub(super) fn observation_matches(
    observation: &Record,
    symbol: &RecordId,
    origin: &RecordId,
    source: &str,
    profile: &RecordId,
) -> bool {
    record_id(observation, "symbol_ref").as_ref() == Some(symbol)
        && record_id(observation, "origin_record").as_ref() == Some(origin)
        && text(observation, "source_snapshot") == Some(source)
        && record_id(observation, "profile").as_ref() == Some(profile)
        && record_id(observation, "fact_revision").is_some()
}

pub(super) fn symbol_matches(
    symbol: &Record,
    project: &ProjectId,
    clone: &RecordId,
    expected_repo: &str,
) -> bool {
    if project_id(symbol, "project_id").as_ref() != Some(project)
        || record_id(symbol, "clone_id").as_ref() != Some(clone)
    {
        return false;
    }
    match symbol_scope_kind(symbol) {
        Some(SymbolScopeKind::EngineNode) => {
            let Some(Value::Object(scope)) = symbol.get("scope") else {
                return false;
            };
            let Some(Value::String(node_id)) = scope.get("node_id") else {
                return false;
            };
            NodeId::parse(node_id).is_ok_and(|parsed| parsed.repo() == expected_repo)
        }
        Some(SymbolScopeKind::ProducerLocal | SymbolScopeKind::ExternalPackage) => true,
        Some(SymbolScopeKind::Unknown) | None => false,
    }
}
