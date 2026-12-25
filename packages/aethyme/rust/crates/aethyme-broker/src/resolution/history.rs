//! The changes and state around one composition step.

use super::*;

pub(super) fn changed_paths(
    store: &CollaborationStore,
    member: &GroupMember,
) -> Result<Vec<String>, ResolutionError> {
    let base = composer::snapshot_entries(store, &member.base)?;
    let result = composer::snapshot_entries(store, &member.result)?;
    let paths: BTreeSet<&Vec<u8>> = base
        .keys()
        .chain(result.keys())
        .filter(|path| base.get(*path) != result.get(*path))
        .collect();
    paths
        .into_iter()
        .map(|path| {
            String::from_utf8(path.clone()).map_err(|_| {
                invalid(format!(
                    "{} changes a path that is not UTF-8; this profile cannot scope it",
                    member.id
                ))
            })
        })
        .collect()
}

/// The accumulator the step at `step` was applied to: the composition of
/// the earlier steps, retained. It is an input to the decision, never
/// offered for acceptance, so atomic grouping is lifted to build it.
/// `None` when nothing came before.
pub(super) fn accumulator_before(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    order: &[String],
    step: usize,
) -> Result<Option<RetainedSnapshot>, ResolutionError> {
    if step == 0 {
        return Ok(None);
    }
    let mut prefix = request.clone();
    prefix.deliveries = order[..step].to_vec();
    for spec in &mut prefix.catalog {
        spec.atomic_group = None;
    }
    let composition = composer::compose(store, repo, &prefix)?;
    match &composition.outcome {
        CompositionOutcome::Candidate(candidate) => Ok(Some(retained_candidate(store, candidate)?)),
        CompositionOutcome::NoChange { .. } => Ok(None),
        other => Err(invalid(format!(
            "rebuilding the accumulator before step {step} gave {}",
            other.code()
        ))),
    }
}

pub(super) fn retained_candidate(
    store: &CollaborationStore,
    candidate: &Candidate,
) -> Result<RetainedSnapshot, ResolutionError> {
    let retained = collaboration_archive::retained(store, &candidate.subject)?
        .ok_or_else(|| invalid(format!("candidate {} is not retained", candidate.subject)))?;
    Ok(RetainedSnapshot {
        commit: candidate.commit.clone(),
        ..retained
    })
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
