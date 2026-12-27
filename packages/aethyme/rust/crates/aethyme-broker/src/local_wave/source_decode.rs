//! Rebuilding a composition source from its payload.

use super::*;

pub(super) fn request_from_payload(
    payload: &CompositionRequestPayload,
) -> Result<CompositionRequest, WaveError> {
    let max_bytes = canonical_u64(&payload.budget.max_bytes, "composition source byte budget")?;
    let catalog = payload
        .catalog
        .iter()
        .map(|item| {
            Ok(composer::ContributionSpec {
                id: item.id.clone(),
                lineage: item.lineage.as_deref().map(id).transpose()?,
                requires: item.requires.clone(),
                atomic_group: item.atomic_group.clone(),
                revision_of: item.revision_of.clone(),
                derived_from: item.derived_from.clone(),
            })
        })
        .collect::<Result<Vec<_>, WaveError>>()?;
    Ok(CompositionRequest {
        baseline: CommitOid::parse(&payload.baseline)?,
        accepted: payload
            .accepted
            .iter()
            .map(|commit| CommitOid::parse(commit).map_err(WaveError::from))
            .collect::<Result<Vec<_>, _>>()?,
        catalog,
        deliveries: payload.deliveries.clone(),
        budget: CompositionBudget {
            max_contributions: payload.budget.max_contributions,
            max_paths: payload.budget.max_paths,
            max_bytes,
            max_merges: payload.budget.max_merges,
        },
    })
}

fn canonical_u64(value: &str, field: &str) -> Result<u64, WaveError> {
    let parsed = value
        .parse::<u64>()
        .map_err(|_| WaveError::Invalid(field.into()))?;
    if parsed.to_string() != value {
        return Err(WaveError::Invalid(field.into()));
    }
    Ok(parsed)
}

pub(super) fn source_from_payload(
    payload: &CompositionSourcePayload,
    reference: &resolution::RecordRef,
) -> Result<CompositionSource, WaveError> {
    if payload.schema_name != COMPOSITION_SOURCE_SCHEMA_NAME
        || payload.version != 1
        || payload.profile != composer::PROVISIONAL_TEXT_PROFILE
        || payload.composition.outcome != "candidate"
        || payload.composition.candidate.producer_kind != "composer"
        || !matches!(
            payload.composition.candidate.producer_profile.as_str(),
            composer::PROVISIONAL_TEXT_PROFILE | ACCEPTED_BASELINE_TEXT_PROFILE
        )
        || payload.composition.candidate.baseline_source != composer::COMPOSER_BASELINE_SOURCE
        || !matches!(
            payload.composition.candidate.mode.as_str(),
            "text" | "hybrid"
        )
    {
        return Err(WaveError::Invalid(
            "composition source record version or profile".into(),
        ));
    }
    let mode = match payload.composition.candidate.mode.as_str() {
        "text" => CompositionMode::Text,
        "hybrid" => CompositionMode::Hybrid,
        _ => unreachable!("validated composition mode"),
    };
    let request = request_from_payload(&payload.request)?;
    let candidate = Candidate {
        subject: snapshot(&payload.composition.candidate.subject)?,
        tree: payload.composition.candidate.tree.clone(),
        commit: CommitOid::parse(&payload.composition.candidate.commit)?,
        baseline: CommitOid::parse(&payload.composition.candidate.baseline)?,
        baseline_source: composer::COMPOSER_BASELINE_SOURCE,
        inputs: payload
            .composition
            .candidate
            .inputs
            .iter()
            .map(|input| {
                Ok(CandidateInput {
                    base: CommitOid::parse(&input.base)?,
                    result: CommitOid::parse(&input.result)?,
                    base_snapshot: input.base_snapshot.as_deref().map(snapshot).transpose()?,
                    result_snapshot: input.result_snapshot.as_deref().map(snapshot).transpose()?,
                })
            })
            .collect::<Result<Vec<_>, WaveError>>()?,
        producer: Producer::Composer {
            profile: payload.composition.candidate.producer_profile.clone(),
        },
        mode,
    };
    let recipe = composer::RecipeRef {
        id: id(&payload.composition.recipe.id)?,
        object: object(&payload.composition.recipe.object)?,
    };
    let usage_bytes = canonical_u64(
        &payload.composition.usage.bytes,
        "composition source usage bytes",
    )?;
    let requirements = payload
        .requirements
        .iter()
        .map(|requirement| RequirementRef {
            id: requirement.id.clone(),
            path: requirement.path.clone(),
        })
        .collect();
    Ok(CompositionSource {
        record: reference.clone(),
        request,
        composition: Composition {
            outcome: CompositionOutcome::Candidate(candidate),
            recipe: Some(recipe),
            order: payload.composition.order.clone(),
            usage: composer::BudgetUsage {
                contributions: payload.composition.usage.contributions,
                paths: payload.composition.usage.paths,
                bytes: usage_bytes,
                merges: payload.composition.usage.merges,
            },
        },
        requirements,
    })
}

pub(super) fn expected_composition_request(
    store: &mut CollaborationStore,
    repo: &Path,
    wave: &Wave,
    pinned: &target::TargetRevision,
    prior: Option<&prior_completion::Binding>,
) -> Result<CompositionRequest, WaveError> {
    let baseline =
        archive::retained(store, &snapshot(&wave.spec.baseline)?)?.ok_or(TargetError::Missing)?;
    let (base_commit, accepted) = if let Some(prior) = prior {
        prior.validate_retained_completion(store)?;
        prior.validate_git_binding(store, repo)?;
        (
            prior.request_baseline_commit().clone(),
            prior.accepted_history(store, pinned)?,
        )
    } else {
        (baseline.commit, Vec::new())
    };
    Ok(CompositionRequest {
        baseline: base_commit,
        accepted,
        catalog: pinned.spec.catalog()?,
        deliveries: wave.spec.selected.clone(),
        budget: CompositionBudget {
            max_contributions: wave.spec.policy.max_group,
            ..CompositionBudget::default()
        },
    })
}
