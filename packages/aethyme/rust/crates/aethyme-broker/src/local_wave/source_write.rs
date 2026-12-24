//! Building and writing the composition source record.

use super::*;

pub(super) fn source_payload(
    wave: &Wave,
    request: &CompositionRequest,
    composition: &Composition,
    requirements: &[RequirementRef],
) -> Result<CompositionSourcePayload, WaveError> {
    let candidate = composition
        .outcome
        .candidate()
        .ok_or_else(|| WaveError::Invalid("composition source is not a candidate".into()))?;
    let recipe = composition
        .recipe
        .as_ref()
        .ok_or_else(|| WaveError::Invalid("candidate source has no recipe".into()))?;
    let (producer_kind, producer_profile) = match &candidate.producer {
        Producer::Composer { profile } => ("composer", profile.clone()),
        Producer::Resolver { .. } | Producer::LegacyGitReplay => {
            return Err(WaveError::Invalid(
                "local composition source has a non-composer producer".into(),
            ));
        }
    };
    Ok(CompositionSourcePayload {
        schema_name: COMPOSITION_SOURCE_SCHEMA_NAME.into(),
        version: 1,
        wave: wave.id.to_string(),
        revision: wave.spec.revision.clone(),
        profile: composer::PROVISIONAL_TEXT_PROFILE.into(),
        request: CompositionRequestPayload {
            baseline: request.baseline.as_str().to_owned(),
            accepted: request
                .accepted
                .iter()
                .map(|commit| commit.as_str().to_owned())
                .collect(),
            catalog: request
                .catalog
                .iter()
                .map(|item| ContributionPayload {
                    id: item.id.clone(),
                    lineage: item.lineage.as_ref().map(ToString::to_string),
                    requires: item.requires.clone(),
                    atomic_group: item.atomic_group.clone(),
                    revision_of: item.revision_of.clone(),
                    derived_from: item.derived_from.clone(),
                })
                .collect(),
            deliveries: request.deliveries.clone(),
            budget: CompositionBudgetPayload {
                max_contributions: request.budget.max_contributions,
                max_paths: request.budget.max_paths,
                max_bytes: request.budget.max_bytes.to_string(),
                max_merges: request.budget.max_merges,
            },
        },
        composition: CompositionPayload {
            outcome: "candidate".into(),
            candidate: CandidatePayload {
                subject: candidate.subject.to_string(),
                tree: candidate.tree.clone(),
                commit: candidate.commit.as_str().to_owned(),
                baseline: candidate.baseline.as_str().to_owned(),
                baseline_source: candidate.baseline_source.into(),
                inputs: candidate
                    .inputs
                    .iter()
                    .map(|input| CandidateInputPayload {
                        base: input.base.as_str().to_owned(),
                        result: input.result.as_str().to_owned(),
                        base_snapshot: input.base_snapshot.as_ref().map(ToString::to_string),
                        result_snapshot: input.result_snapshot.as_ref().map(ToString::to_string),
                    })
                    .collect(),
                producer_kind: producer_kind.into(),
                producer_profile,
                mode: candidate.mode.code().into(),
            },
            recipe: RecordRefPayload {
                id: recipe.id.to_string(),
                object: recipe.object.hex(),
            },
            order: composition.order.clone(),
            usage: BudgetUsagePayload {
                contributions: composition.usage.contributions,
                paths: composition.usage.paths,
                bytes: composition.usage.bytes.to_string(),
                merges: composition.usage.merges,
            },
        },
        requirements: requirements
            .iter()
            .map(|requirement| RequirementPayload {
                id: requirement.id.clone(),
                path: requirement.path.clone(),
            })
            .collect(),
    })
}

pub(super) fn recipe_has_accepted_baseline(
    store: &CollaborationStore,
    composition: &Composition,
) -> Result<bool, WaveError> {
    let Some(recipe) = composition.recipe.as_ref() else {
        return Ok(false);
    };
    Ok(composer::read_recipe(store, recipe)?
        .get("accepted_baseline")
        .is_some())
}

pub(super) fn ensure_resolution_supported(
    store: &CollaborationStore,
    composition: &Composition,
) -> Result<(), WaveError> {
    if recipe_has_accepted_baseline(store, composition)? {
        Err(WaveError::ResolutionUnsupported)
    } else {
        Ok(())
    }
}

pub(super) fn write_source_record(
    store: &CollaborationStore,
    wave: &Wave,
    request: &CompositionRequest,
    composition: &Composition,
    requirements: &[RequirementRef],
) -> Result<resolution::RecordRef, WaveError> {
    let payload = source_payload(wave, request, composition, requirements)?;
    let bytes = serde_json::to_vec(&payload)?;
    if bytes.len() > COMPOSITION_SOURCE_MAX_BYTES {
        return Err(WaveError::Invalid(
            "composition source record exceeds its byte limit".into(),
        ));
    }
    let record = Record::decode(&bytes, &[&COMPOSITION_SOURCE_SCHEMA])
        .map_err(|error| WaveError::Invalid(format!("composition source record: {error}")))?;
    let object = archive::put_object(store, &record.canonical_bytes())?;
    Ok(resolution::RecordRef {
        id: record.id(),
        object,
    })
}
