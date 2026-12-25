//! Current revisions and validating the source.

use super::*;

pub(super) fn current(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    spec: &Spec,
) -> Result<(), NativeGateError> {
    target::authorize(store, owner)?;
    let status = target::status(store, owner.target())?;
    if owner.target() != spec.target
        || owner.authority_epoch().as_str() != spec.epoch
        || status.revision.as_ref().map(RecordId::as_str) != Some(spec.revision.as_str())
        || !(status.phase == target::Phase::Verifying
            || (status.phase == target::Phase::WaitingForInput
                && status.resume_phase == Some(target::Phase::Verifying)))
    {
        return Err(NativeGateError::Binding(
            "current target revision, epoch or dispatch phase",
        ));
    }
    let w = wave::load(store, &id(&spec.wave)?)?;
    if w.phase != WavePhase::Verifying
        || w.spec.target != spec.target
        || w.spec.revision != spec.revision
        || w.spec.baseline != spec.baseline
        || w.candidate_commit.as_ref().map(CommitOid::as_str) != Some(spec.commit.as_str())
        || w.candidate_snapshot.as_ref().map(SourceSnapshotId::as_str)
            != Some(spec.subject.as_str())
        || w.recipe_object.map(|d| d.hex()) != spec.recipe
        || w.resolution_result.is_some() != spec.synthesized_group.is_some()
    {
        return Err(NativeGateError::Binding(
            "current wave candidate, recipe or baseline",
        ));
    }
    Ok(())
}

pub(crate) fn validate_source(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    repo: &Path,
    spec: &Spec,
) -> Result<crate::types::VerificationCandidate, NativeGateError> {
    let _archive_guard = crate::collaboration_gc::archive_use(store)?;
    let _response_guard = crate::collaboration_sensitive::response_use(store)?;
    let candidate = commit(&spec.commit)?;
    let baseline = commit(&spec.base_commit)?;
    if archive::raw_commit_tree(repo, &candidate)? != spec.tree
        || archive::snapshot_of_commit(repo, &candidate)?.id() != snapshot(&spec.subject)?
        || archive::snapshot_of_commit(repo, &baseline)?.id() != snapshot(&spec.baseline)?
    {
        return Err(NativeGateError::Binding(
            "raw Git candidate or baseline source",
        ));
    }
    let w = wave::load(store, &id(&spec.wave)?)?;
    if let Some(expected_provenance) = &spec.synthesized_group {
        let (synthesis, provenance) = wave::read_synthesized_wave_result(store, repo, &w)?
            .ok_or(NativeGateError::Mismatch)?;
        if &provenance != expected_provenance || w.spec.baseline != spec.baseline {
            return Err(NativeGateError::Binding(
                "synthesized result or provenance differs from the current wave",
            ));
        }
        wave::validate_synthesized_group_roots(store, &w, &synthesis, &provenance)?;
        let (source_wave, source) =
            wave::load_composition_source(store, owner, repo, &id(&spec.wave)?)?;
        if source_wave != w {
            return Err(NativeGateError::Binding("current synthesized wave"));
        }
        match (&spec.recipe, source.as_ref()) {
            (Some(recipe), Some(source))
                if source
                    .composition
                    .recipe
                    .as_ref()
                    .is_some_and(|reference| reference.object.hex() == *recipe) =>
            {
                let recipe_ref = source
                    .composition
                    .recipe
                    .as_ref()
                    .ok_or(NativeGateError::Mismatch)?;
                let recipe_bytes = archive::read_object(store, &recipe_ref.object)?;
                let recipe_body: Value = serde_json::from_slice(&recipe_bytes)?;
                if recipe_body.get("seeded_conflict").is_some() {
                    let candidate = source
                        .composition
                        .outcome
                        .candidate()
                        .ok_or(NativeGateError::Mismatch)?;
                    let inputs = candidate
                        .inputs
                        .iter()
                        .map(|input| input.result.as_str().to_owned())
                        .collect::<Vec<_>>();
                    if candidate.mode != crate::composition::CompositionMode::Hybrid
                        || candidate.subject.as_str() != spec.subject
                        || candidate.tree != spec.tree
                        || candidate.commit.as_str() != spec.commit
                        || candidate.baseline.as_str() != spec.base_commit
                        || inputs != spec.inputs
                        || Some(&candidate.subject) != w.candidate_snapshot.as_ref()
                        || Some(&candidate.commit) != w.candidate_commit.as_ref()
                        || synthesis.candidate.baseline.as_str() != spec.base_commit
                    {
                        return Err(NativeGateError::Binding(
                            "native gate spec does not use the complete seeded suffix candidate",
                        ));
                    }
                } else if synthesis.candidate.subject.as_str() != spec.subject
                    || synthesis.candidate.tree != spec.tree
                    || synthesis.candidate.commit.as_str() != spec.commit
                    || synthesis.candidate.baseline.as_str() != spec.base_commit
                    || synthesis
                        .candidate
                        .inputs
                        .iter()
                        .map(|input| input.result.as_str().to_owned())
                        .collect::<Vec<_>>()
                        != spec.inputs
                {
                    return Err(NativeGateError::Binding(
                        "native gate spec differs from its exact settled synthesized candidate",
                    ));
                }
            }
            (None, None) if w.recipe_object.is_none() && w.composition_source.is_none() => {
                if synthesis.candidate.subject.as_str() != spec.subject
                    || synthesis.candidate.tree != spec.tree
                    || synthesis.candidate.commit.as_str() != spec.commit
                    || synthesis.candidate.baseline.as_str() != spec.base_commit
                    || synthesis
                        .candidate
                        .inputs
                        .iter()
                        .map(|input| input.result.as_str().to_owned())
                        .collect::<Vec<_>>()
                        != spec.inputs
                {
                    return Err(NativeGateError::Binding(
                        "legacy synthesized spec differs from its exact result",
                    ));
                }
            }
            _ => return Err(NativeGateError::Binding("original composition source")),
        }
        return Ok(crate::types::VerificationCandidate {
            base: spec.base_commit.clone(),
            inputs: spec.inputs.clone(),
            tree: spec.tree.clone(),
            commit: spec.commit.clone(),
        });
    }
    if w.resolution_result.is_some() {
        return Err(NativeGateError::Binding(
            "synthesized result is absent from the native gate Spec",
        ));
    }
    let recipe_hex = spec.recipe.as_deref().ok_or(NativeGateError::Mismatch)?;
    let bytes = archive::read_object(store, &digest(recipe_hex)?)?;
    let recipe = Record::decode(&bytes, &[&crate::composer::COMPOSITION_RECIPE_SCHEMA])
        .map_err(|_| NativeGateError::Mismatch)?;
    if recipe.canonical_bytes() != bytes {
        return Err(NativeGateError::Binding("canonical composition recipe"));
    }
    let body: Value = serde_json::from_slice(&bytes)?;
    if body["candidate"] != spec.subject
        || body["candidate_commit"] != spec.commit
        || body["baseline"] != spec.baseline
        || body["baseline_commit"] != spec.base_commit
        || recipe_inputs(store, &body)? != spec.inputs
    {
        return Err(NativeGateError::Binding(
            "composition recipe candidate, baseline or inputs",
        ));
    }
    match &w.spec.prior_completion {
        Some(_) => {
            let revision = target::load_revision(store, &id(&spec.revision)?)?;
            let prior = wave::prior_completion::load(store, owner, &w, &revision)?
                .ok_or(NativeGateError::Mismatch)?;
            prior.validate_retained_completion(store)?;
            prior.validate_git_binding(store, repo)?;
            if body["accepted_baseline"] != prior.recipe_binding()
                || prior.request_baseline_commit().as_str() != spec.base_commit
                || body["profile"] != prior.producer_profile()
            {
                return Err(NativeGateError::Binding(
                    "accepted-baseline recipe differs from prior private completion",
                ));
            }
        }
        None if !body["accepted_baseline"].is_null() => {
            return Err(NativeGateError::Binding(
                "unexpected accepted-baseline recipe",
            ));
        }
        None => (),
    }
    let revision = target::load_revision(store, &id(&spec.revision)?)?;
    let mut ordered = Vec::new();
    for row in body["order"].as_array().ok_or(NativeGateError::Mismatch)? {
        let alias = row["id"].as_str().ok_or(NativeGateError::Mismatch)?;
        let authorized = revision
            .spec
            .contributions
            .iter()
            .find(|c| c.id == alias)
            .ok_or(NativeGateError::Mismatch)?;
        if row["lineage"] != authorized.lineage {
            return Err(NativeGateError::Mismatch);
        }
        ordered.push(alias.to_string());
    }
    ordered.sort();
    let mut selected = w.spec.selected.clone();
    selected.sort();
    if ordered != selected {
        return Err(NativeGateError::Binding(
            "wave selection differs from applied recipe",
        ));
    }
    Ok(crate::types::VerificationCandidate {
        base: spec.base_commit.clone(),
        inputs: spec.inputs.clone(),
        tree: spec.tree.clone(),
        commit: spec.commit.clone(),
    })
}
