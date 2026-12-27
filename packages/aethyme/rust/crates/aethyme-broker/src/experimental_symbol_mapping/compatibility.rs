//! Scopes, coordinates and origins.

use super::*;

pub(super) fn mapping_scope_compatibility(
    left: &Record,
    right: &Record,
) -> Result<(), &'static str> {
    match (symbol_scope_kind(left), symbol_scope_kind(right)) {
        (Some(SymbolScopeKind::ExternalPackage), Some(SymbolScopeKind::ExternalPackage)) => {
            let Some((left_producer, left_package, left_version)) =
                external_package_coordinates(left)
            else {
                return Err("symbol_scope_mismatch");
            };
            let Some((right_producer, right_package, right_version)) =
                external_package_coordinates(right)
            else {
                return Err("symbol_scope_mismatch");
            };
            if left_version != right_version {
                return Err("cross_version_mapping_unproven");
            }
            if left_producer != right_producer || left_package != right_package {
                return Err("symbol_scope_mismatch");
            }
            Ok(())
        }
        (Some(SymbolScopeKind::ExternalPackage), _)
        | (_, Some(SymbolScopeKind::ExternalPackage)) => Err("symbol_scope_mismatch"),
        _ => Ok(()),
    }
}

fn external_package_coordinates(record: &Record) -> Option<(&str, &str, &str)> {
    let Value::Object(scope) = record.get("scope")? else {
        return None;
    };
    let Value::String(producer) = scope.get("producer_namespace")? else {
        return None;
    };
    let Value::String(package) = scope.get("package")? else {
        return None;
    };
    let Value::String(version) = scope.get("version")? else {
        return None;
    };
    Some((producer, package, version))
}

pub(super) fn origin_matches(
    origin: &Record,
    project: &ProjectId,
    clone: &RecordId,
    symbol: &RecordId,
    profile: &RecordId,
    observation: &Record,
) -> bool {
    project_id(origin, "project_id").as_ref() == Some(project)
        && record_id(origin, "clone_id").as_ref() == Some(clone)
        && record_id(origin, "symbol_ref").as_ref() == Some(symbol)
        && record_id(origin, "profile").as_ref() == Some(profile)
        && text(origin, "source_snapshot") == text(observation, "source_snapshot")
        && record_id(origin, "fact_revision") == record_id(observation, "fact_revision")
        && text(origin, "authority") == Some(SYMBOL_MAPPING_AUTHORITY)
        && text(origin, "origin_namespace").is_some()
}
