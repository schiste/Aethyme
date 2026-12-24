//! Validating an execution specification.

use super::*;

pub(super) fn reference(value: &str) -> Result<RecordId, SnapshotError> {
    RecordId::parse(value).map_err(|_| SnapshotError::Invalid("digest reference".into()))
}

pub(super) fn source(value: &str) -> Result<SourceSnapshotId, SnapshotError> {
    SourceSnapshotId::parse(value).map_err(|_| SnapshotError::Invalid("source reference".into()))
}

pub(super) fn text(value: &str) -> bool {
    value.len() <= 4096 && !value.contains('\0')
}

pub(super) fn validate(spec: &ExecutionSpec) -> Result<Vec<SourceSnapshotId>, SnapshotError> {
    if spec.materialization_profile != MATERIALIZATION_PROFILE
        || !matches!(spec.profile.architecture.as_str(), "arm64" | "amd64")
    {
        return Err(SnapshotError::Unsupported(
            "materialization or architecture".into(),
        ));
    }
    reference(&spec.profile.build_image)?;
    reference(&spec.profile.verifier_image)?;
    reference(&spec.profile.runtime_profile)?;
    reference(&spec.assertion_inventory)?;
    limits(spec.profile.build_limits)?;
    limits(spec.profile.verifier_limits)?;
    command(&spec.build)?;
    command(&spec.verify)?;
    let mut inputs = vec![source(&spec.candidate_source)?, source(&spec.harness)?];
    for value in [&spec.dependencies, &spec.configuration, &spec.dataset]
        .into_iter()
        .flatten()
    {
        inputs.push(source(value)?);
    }
    if let Some(preparation) = &spec.preparation {
        reference(&preparation.recipe)?;
        if preparation.inputs.len() > 32 {
            return Err(SnapshotError::Limit);
        }
        // Order is significant: the preparation witness does not invent a set.
        for value in &preparation.inputs {
            inputs.push(source(value)?);
        }
        inputs.push(source(&preparation.materialized_source)?);
    }
    inputs.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    inputs.dedup();
    Ok(inputs)
}
