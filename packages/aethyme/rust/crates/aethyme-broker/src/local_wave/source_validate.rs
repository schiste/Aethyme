//! Checking a composition source against its wave.

use super::*;

fn expected_source_provenance(
    prior: Option<&prior_completion::Binding>,
) -> Result<(&'static str, Option<serde_json::Value>), WaveError> {
    let Some(prior) = prior else {
        return Ok((composer::PROVISIONAL_TEXT_PROFILE, None));
    };
    Ok((prior.producer_profile(), Some(prior.recipe_binding())))
}

pub(super) fn prior_completion_recipe_matches(
    recipe: &serde_json::Value,
    expected: Option<&serde_json::Value>,
) -> bool {
    recipe.get("accepted_baseline") == expected
}

pub(super) fn requirement_payloads(requirements: &[RequirementRef]) -> Vec<RequirementPayload> {
    requirements
        .iter()
        .map(|requirement| RequirementPayload {
            id: requirement.id.clone(),
            path: requirement.path.clone(),
        })
        .collect()
}

pub(super) fn validate_source_context(
    store: &mut CollaborationStore,
    repo: &Path,
    owner: &ControllerOwner,
    wave: &Wave,
    pinned: &target::TargetRevision,
    payload: &CompositionSourcePayload,
    source: &CompositionSource,
) -> Result<(), WaveError> {
    if payload.wave != wave.id.as_str()
        || payload.revision != wave.spec.revision
        || payload.profile != pinned.spec.composer_profile
        || payload.profile != composer::PROVISIONAL_TEXT_PROFILE
        || wave.phase != WavePhase::Verifying
        || wave.spec.target != owner.target()
        || wave.spec.issuer != owner.issuer()
    {
        return Err(WaveError::Stale);
    }
    let prior = prior_completion::load(store, owner, wave, pinned)?;
    if let Some(prior) = &prior {
        prior.validate_retained_completion(store)?;
        prior.validate_git_binding(store, repo)?;
    }
    let expected = expected_composition_request(store, repo, wave, pinned, prior.as_ref())?;
    let (expected_producer_profile, expected_prior_completion) =
        expected_source_provenance(prior.as_ref())?;
    if source.request.baseline != expected.baseline
        || source.request.accepted != expected.accepted
        || source.request.catalog != expected.catalog
        || source.request.deliveries != expected.deliveries
        || source.request.budget != expected.budget
    {
        return Err(WaveError::Invalid(
            "composition source request does not match the pinned wave".into(),
        ));
    }
    let expected_requirements = pinned
        .spec
        .requirements
        .iter()
        .map(|id| RequirementRef {
            id: id.clone(),
            path: None,
        })
        .collect::<Vec<_>>();
    if source.requirements != expected_requirements
        || payload.requirements != requirement_payloads(&expected_requirements)
    {
        return Err(WaveError::Invalid(
            "composition source requirements do not match the pinned revision".into(),
        ));
    }
    let candidate = source
        .composition
        .outcome
        .candidate()
        .ok_or_else(|| WaveError::Invalid("composition source has no candidate".into()))?;
    let recipe = source
        .composition
        .recipe
        .as_ref()
        .ok_or_else(|| WaveError::Invalid("composition source has no recipe".into()))?;
    if (wave.resolution_result.is_none()
        && (wave.candidate_snapshot.as_ref() != Some(&candidate.subject)
            || wave.candidate_commit.as_ref() != Some(&candidate.commit)))
        || wave.recipe_object.as_ref() != Some(&recipe.object)
        || source.record != *wave.composition_source.as_ref().ok_or(WaveError::Stale)?
        || candidate.baseline != source.request.baseline
        || candidate.producer.profile() != expected_producer_profile
        || !matches!(
            candidate.mode,
            CompositionMode::Text | CompositionMode::Hybrid
        )
        || candidate.baseline_source != composer::COMPOSER_BASELINE_SOURCE
        || archive::raw_commit_tree(repo, &candidate.commit)? != candidate.tree
    {
        return Err(WaveError::Invalid(
            "composition source candidate does not match the current wave".into(),
        ));
    }
    archive::retained(store, &candidate.subject)?.ok_or(TargetError::Missing)?;
    if archive::snapshot_of_commit(repo, &candidate.commit)?.id() != candidate.subject {
        return Err(WaveError::Invalid(
            "composition source subject and commit disagree".into(),
        ));
    }
    let recipe_record = composer::read_recipe(store, recipe)?;
    let recipe_json: serde_json::Value = serde_json::from_slice(&recipe_record.canonical_bytes())?;
    let seeded_recipe = recipe_json.get("seeded_conflict").is_some();
    match (
        wave.resolution_request.is_some(),
        wave.resolution_result.is_some(),
        seeded_recipe,
        candidate.mode,
    ) {
        (false, false, false, CompositionMode::Text)
            if wave.candidate_snapshot.as_ref() == Some(&candidate.subject)
                && wave.candidate_commit.as_ref() == Some(&candidate.commit) => {}
        (true, true, false, CompositionMode::Text) => {}
        (true, true, true, CompositionMode::Hybrid) => {
            let (seed, provenance) =
                read_synthesized_wave_result(store, repo, wave)?.ok_or(WaveError::Stale)?;
            if seed.candidate.subject == candidate.subject
                || provenance.candidate_subject != seed.candidate.subject.as_str()
                || provenance.candidate_commit != seed.candidate.commit.as_str()
                || wave.candidate_snapshot.as_ref() != Some(&candidate.subject)
                || wave.candidate_commit.as_ref() != Some(&candidate.commit)
            {
                return Err(WaveError::Invalid(
                    "seeded hybrid candidate differs from the current wave".into(),
                ));
            }
        }
        _ => {
            return Err(WaveError::Invalid(
                "composition mode, seed provenance, and wave result do not agree".into(),
            ));
        }
    }
    if !prior_completion_recipe_matches(&recipe_json, expected_prior_completion.as_ref()) {
        return Err(WaveError::Invalid(
            "composition recipe prior completion does not match the wave".into(),
        ));
    }
    if recipe_json["candidate"].as_str() != Some(candidate.subject.as_str())
        || recipe_json["candidate_commit"].as_str() != Some(candidate.commit.as_str())
        || recipe_json["baseline_commit"].as_str() != Some(source.request.baseline.as_str())
        || recipe_json["profile"].as_str() != Some(candidate.producer.profile())
    {
        return Err(WaveError::Invalid(
            "composition source candidate disagrees with its recipe".into(),
        ));
    }
    let baseline_snapshot = recipe_json["baseline"]
        .as_str()
        .ok_or_else(|| WaveError::Invalid("composition recipe baseline".into()))?;
    let baseline_snapshot = snapshot(baseline_snapshot)?;
    archive::retained(store, &baseline_snapshot)?.ok_or(TargetError::Missing)?;
    if archive::snapshot_of_commit(repo, &source.request.baseline)?.id() != baseline_snapshot {
        return Err(WaveError::Invalid(
            "composition recipe baseline snapshot changed".into(),
        ));
    }
    let recipe_order = recipe_json["order"]
        .as_array()
        .ok_or_else(|| WaveError::Invalid("composition recipe order".into()))?;
    if recipe_order.len() != source.composition.order.len()
        || candidate.inputs.len() != recipe_order.len()
        || recipe_order
            .iter()
            .zip(&source.composition.order)
            .any(|(entry, id)| entry["id"].as_str() != Some(id.as_str()))
    {
        return Err(WaveError::Invalid(
            "composition source order does not match its recipe".into(),
        ));
    }
    for (entry, input) in recipe_order.iter().zip(&candidate.inputs) {
        let base_text = entry["base"]
            .as_str()
            .ok_or_else(|| WaveError::Invalid("composition recipe input base".into()))?;
        let result_text = entry["result"]
            .as_str()
            .ok_or_else(|| WaveError::Invalid("composition recipe input result".into()))?;
        let base = snapshot(base_text)?;
        let result = snapshot(result_text)?;
        let contribution_id = entry["id"]
            .as_str()
            .ok_or_else(|| WaveError::Invalid("composition recipe input id".into()))?;
        let lineage_text = entry["lineage"]
            .as_str()
            .ok_or_else(|| WaveError::Invalid("composition recipe input lineage".into()))?;
        let contribution = source
            .request
            .catalog
            .iter()
            .find(|contribution| contribution.id == contribution_id)
            .ok_or_else(|| {
                WaveError::Invalid("composition recipe contribution is not requested".into())
            })?;
        let lineage = contribution.lineage.as_ref().ok_or_else(|| {
            WaveError::Invalid("composition recipe lineage is not retained".into())
        })?;
        if lineage.as_str() != lineage_text {
            return Err(WaveError::Invalid(
                "composition recipe lineage does not match the pinned request".into(),
            ));
        }
        let retained =
            archive::retained_contribution(store, lineage)?.ok_or(TargetError::Missing)?;
        if input.base_snapshot.as_ref() != Some(&base)
            || input.result_snapshot.as_ref() != Some(&result)
            || retained.base.snapshot_id != base
            || retained.result.snapshot_id != result
            || archive::snapshot_of_commit(repo, &input.base)?.id() != base
            || archive::snapshot_of_commit(repo, &input.result)?.id() != result
        {
            return Err(WaveError::Invalid(
                "composition source input does not match its recipe".into(),
            ));
        }
    }
    if source.composition.usage.contributions > source.request.budget.max_contributions
        || source.composition.usage.paths > source.request.budget.max_paths
        || source.composition.usage.bytes > source.request.budget.max_bytes
        || source.composition.usage.merges > source.request.budget.max_merges
    {
        return Err(WaveError::Invalid(
            "composition source usage exceeds its request budget".into(),
        ));
    }
    Ok(())
}
