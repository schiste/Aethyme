//! Normalizing a target specification.

use super::*;

pub(super) fn nonempty(value: &str, label: &str) -> Result<(), TargetError> {
    if value.trim().is_empty() || value.len() > 4096 || value.contains('\0') {
        return Err(TargetError::Invalid(label.into()));
    }
    Ok(())
}

pub(super) fn record_id(value: &str) -> Result<RecordId, TargetError> {
    RecordId::parse(value).map_err(|_| TargetError::Invalid(format!("record ID {value}")))
}

#[cfg(test)]
pub(super) fn normalize(spec: TargetSpec) -> Result<TargetSpec, TargetError> {
    normalize_with_d10(spec, false)
}

pub(super) fn normalize_with_d10(
    mut spec: TargetSpec,
    allow_duplicate_lineage: bool,
) -> Result<TargetSpec, TargetError> {
    nonempty(&spec.objective, "objective")?;
    nonempty(&spec.composer_profile, "composer profile")?;
    record_id(&spec.objective_authorization)?;
    record_id(&spec.acceptance_policy)?;
    SourceSnapshotId::parse(&spec.baseline).map_err(|_| TargetError::Invalid("baseline".into()))?;
    if spec.contributions.is_empty() || spec.contributions.len() > 1024 || spec.selected.is_empty()
    {
        return Err(TargetError::Invalid(
            "require 1..1024 contributions and a nonempty selection".into(),
        ));
    }
    fn set(values: &mut [String]) -> Result<(), TargetError> {
        values.sort();
        if values.windows(2).any(|p| p[0] == p[1]) {
            return Err(TargetError::Invalid("duplicate set member".into()));
        }
        Ok(())
    }
    set(&mut spec.requirements)?;
    for r in &spec.requirements {
        record_id(r)?;
    }
    spec.contributions.sort_by(|a, b| a.id.cmp(&b.id));
    for c in &mut spec.contributions {
        nonempty(&c.id, "contribution")?;
        record_id(&c.lineage)?;
        if let Some(group) = &c.atomic_group {
            nonempty(group, "atomic group")?;
        }
        set(&mut c.requires)?;
        set(&mut c.derived_from)?;
    }
    let catalog: BTreeMap<_, _> = spec
        .contributions
        .iter()
        .map(|c| (c.id.as_str(), c))
        .collect();
    let selected: BTreeSet<_> = spec.selected.iter().map(String::as_str).collect();
    if catalog.len() != spec.contributions.len() || selected.len() != spec.selected.len() {
        return Err(TargetError::Invalid(
            "duplicate contribution or selection".into(),
        ));
    }
    // Different aliases for the same exact input must not grant two obligations.
    let lineages: BTreeSet<_> = spec.contributions.iter().map(|c| &c.lineage).collect();
    if !allow_duplicate_lineage && lineages.len() != catalog.len() {
        return Err(TargetError::Invalid("duplicate lineage alias".into()));
    }
    for id in &selected {
        if !catalog.contains_key(id) {
            return Err(TargetError::Invalid(format!("unknown selection {id}")));
        }
    }
    if serde_json::to_vec(&spec)?.len() > 1024 * 1024 {
        return Err(TargetError::Invalid("target too large".into()));
    }
    Ok(spec)
}
