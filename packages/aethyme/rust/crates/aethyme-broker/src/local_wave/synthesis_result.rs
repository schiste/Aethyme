//! Reading the retained result of a synthesized wave.

use super::*;

/// Re-read an attached result through the exact settled ledger binding and
/// prove either full selected coverage (direct attachment) or the exact
/// frozen prefix and recipe binding (suffix continuation).
pub(crate) fn read_synthesized_wave_result(
    store: &mut CollaborationStore,
    repo: &Path,
    wave: &Wave,
) -> Result<Option<(resolution::UnverifiedSynthesis, SynthesizedGroupProvenance)>, WaveError> {
    let _archive_guard = archive_use(store)?;
    let _response_guard = crate::collaboration_sensitive::response_use(store)?;
    let (Some(request_ref), Some(result_ref)) = (&wave.resolution_request, &wave.resolution_result)
    else {
        if wave.resolution_request.is_none() && wave.resolution_result.is_none() {
            return Ok(None);
        }
        return Err(WaveError::Invalid(
            "synthesized result requires an exact request/result pair".into(),
        ));
    };
    if wave.phase != WavePhase::Verifying {
        return Err(WaveError::ResolutionUnsupported);
    }
    let pinned = target::load_revision(store, &id(&wave.spec.revision)?)?;
    let prior = prior_completion::load_retained(store, wave, &pinned)?;
    let synthesis =
        resolution::read_synthesized_attempt_result_for_refs(store, repo, request_ref, result_ref)?;
    if synthesis.status.request != *request_ref
        || synthesis.group_record != *result_ref
        || synthesis.request.record() != request_ref
        || synthesis.candidate.producer
            != (Producer::Resolver {
                profile: resolution::SYNTHESIS_PROFILE.into(),
            })
        || synthesis.candidate.mode != CompositionMode::Synthesized
        || synthesis.candidate.baseline_source != composer::COMPOSER_BASELINE_SOURCE
        || synthesis.candidate.baseline != synthesis.request.baseline().commit
        || synthesis.request.baseline().snapshot_id.as_str() != wave.spec.baseline
        || prior.as_ref().is_some_and(|binding| {
            binding
                .validate_request_baseline(&synthesis.request, wave)
                .is_err()
        })
    {
        return Err(WaveError::Invalid(
            "synthesized group differs from the current request or candidate contract".into(),
        ));
    }
    let recipe = recipe_json_for_wave(store, wave)?;
    let seeded_binding = seeded_conflict_binding_for_wave(
        store,
        repo,
        wave,
        request_ref,
        result_ref,
        &synthesis,
        recipe.as_ref(),
    )?;
    if let Some(binding) = &seeded_binding {
        if synthesis.candidate.subject.as_str()
            == wave
                .candidate_snapshot
                .as_ref()
                .map(SourceSnapshotId::as_str)
                .unwrap_or_default()
            && synthesis.candidate.commit.as_str()
                == wave
                    .candidate_commit
                    .as_ref()
                    .map(CommitOid::as_str)
                    .unwrap_or_default()
        {
            return Err(WaveError::Invalid(
                "seed candidate was relabeled as the complete suffix candidate".into(),
            ));
        }
        validate_seeded_synthesis_prefix(wave, binding, result_ref, &synthesis)?;
    } else if wave.candidate_snapshot.as_ref() != Some(&synthesis.candidate.subject)
        || wave.candidate_commit.as_ref() != Some(&synthesis.candidate.commit)
    {
        return Err(WaveError::Invalid(
            "synthesized group differs from the current request or candidate contract".into(),
        ));
    }

    let revision = pinned;
    if revision.target != wave.spec.target || revision.issuer != wave.spec.issuer {
        return Err(WaveError::Stale);
    }
    let mut selected = BTreeMap::new();
    let mut selected_lineages = BTreeSet::new();
    for selected_id in &wave.spec.selected {
        let contribution = revision
            .spec
            .contributions
            .iter()
            .find(|contribution| contribution.id == *selected_id)
            .ok_or(WaveError::Stale)?;
        let lineage = contribution.lineage.as_str();
        if !selected_lineages.insert(lineage.to_owned())
            || selected
                .insert(selected_id.clone(), lineage.to_owned())
                .is_some()
        {
            return Err(WaveError::Invalid(
                "selected lineages and contribution ids must be unique".into(),
            ));
        }
    }

    let mut request_members = BTreeMap::new();
    for member in synthesis
        .request
        .contents()
        .iter()
        .chain(synthesis.request.members())
    {
        let lineage = member.lineage.as_str().to_owned();
        if request_members
            .get(&lineage)
            .is_some_and(|previous| *previous != member)
        {
            return Err(WaveError::Invalid(
                "request contains conflicting inputs for one lineage".into(),
            ));
        }
        request_members.insert(lineage, member);
    }
    let expected_lineages = if let Some(binding) = &seeded_binding {
        let prefix_len = synthesis.request.contents().len() + 1;
        binding
            .plan_payload
            .order
            .iter()
            .take(prefix_len)
            .map(|entry| entry.lineage.clone())
            .collect::<BTreeSet<_>>()
    } else {
        selected_lineages.clone()
    };
    if request_members.keys().cloned().collect::<BTreeSet<_>>() != expected_lineages
        || !expected_lineages.is_subset(&selected_lineages)
    {
        return Err(WaveError::Invalid(
            "synthesized inputs do not cover the exact authorized resolver group".into(),
        ));
    }

    let selected_for_result = selected
        .iter()
        .filter(|(_, lineage)| expected_lineages.contains(*lineage))
        .map(|(selected_id, lineage)| (selected_id.clone(), lineage.clone()))
        .collect::<Vec<_>>();
    if selected_for_result.len() != expected_lineages.len() {
        return Err(WaveError::Invalid(
            "synthesized input selection has duplicate or missing lineages".into(),
        ));
    }
    let mut expected_inputs = selected_for_result
        .iter()
        .map(|(selected_id, lineage)| {
            let member = request_members.get(lineage).ok_or_else(|| {
                WaveError::Invalid("selected synthesized input is absent from request".into())
            })?;
            if member.id.as_str() != selected_id {
                return Err(WaveError::Invalid(
                    "request input id does not match the selected contribution".into(),
                ));
            }
            let retained = archive::retained_contribution(store, &member.lineage)?
                .ok_or(TargetError::Missing)?;
            if retained.base.snapshot_id != member.base
                || retained.result.snapshot_id != member.result
                || retained.base.commit != member.base_commit
                || retained.result.commit != member.result_commit
                || archive::snapshot_of_commit(repo, &member.base_commit)?.id() != member.base
                || archive::snapshot_of_commit(repo, &member.result_commit)?.id() != member.result
            {
                return Err(WaveError::Invalid(
                    "selected input differs from its retained lineage".into(),
                ));
            }
            Ok((
                member.base.as_str().to_owned(),
                member.result.as_str().to_owned(),
                member.base_commit.as_str().to_owned(),
                member.result_commit.as_str().to_owned(),
            ))
        })
        .collect::<Result<Vec<_>, WaveError>>()?;
    let mut actual_inputs = synthesis
        .candidate
        .inputs
        .iter()
        .map(|input| {
            Ok((
                input
                    .base_snapshot
                    .as_ref()
                    .ok_or_else(|| {
                        WaveError::Invalid("synthesized base snapshot is missing".into())
                    })?
                    .as_str()
                    .to_owned(),
                input
                    .result_snapshot
                    .as_ref()
                    .ok_or_else(|| {
                        WaveError::Invalid("synthesized result snapshot is missing".into())
                    })?
                    .as_str()
                    .to_owned(),
                input.base.as_str().to_owned(),
                input.result.as_str().to_owned(),
            ))
        })
        .collect::<Result<Vec<_>, WaveError>>()?;
    actual_inputs.sort();
    expected_inputs.sort();
    if actual_inputs != expected_inputs {
        return Err(WaveError::Invalid(
            "synthesized candidate inputs differ from the selected lineages".into(),
        ));
    }
    let inputs = selected_for_result
        .iter()
        .map(|(selected_id, lineage)| {
            let member = request_members[lineage];
            SynthesizedGroupInput {
                id: selected_id.clone(),
                lineage: lineage.clone(),
                base_snapshot: member.base.to_string(),
                result_snapshot: member.result.to_string(),
                base_commit: member.base_commit.as_str().to_owned(),
                result_commit: member.result_commit.as_str().to_owned(),
            }
        })
        .collect();
    let provenance = SynthesizedGroupProvenance {
        schema: SYNTHESIZED_GROUP_PROVENANCE_SCHEMA.into(),
        version: 1,
        trust: "unverified_local".into(),
        request_record_id: request_ref.id.to_string(),
        request_object: request_ref.object.hex(),
        group_record_id: result_ref.id.to_string(),
        group_object: result_ref.object.hex(),
        input_manifest_sha256: synthesis.input_manifest.sha256.clone(),
        baseline_snapshot: synthesis.request.baseline().snapshot_id.to_string(),
        baseline_commit: synthesis.request.baseline().commit.as_str().to_owned(),
        candidate_subject: synthesis.candidate.subject.to_string(),
        candidate_tree: synthesis.candidate.tree.clone(),
        candidate_commit: synthesis.candidate.commit.as_str().to_owned(),
        inputs,
    };
    Ok(Some((synthesis, provenance)))
}
