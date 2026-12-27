//! Matching a historical synthesis seed against Git.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HistoricalCandidateIdentity<'a> {
    pub(super) subject: &'a str,
    pub(super) commit: &'a str,
    pub(super) tree: &'a str,
}

pub(super) fn historical_synthesis_candidate_bindings_match(
    final_candidate: HistoricalCandidateIdentity<'_>,
    resolver_candidate: HistoricalCandidateIdentity<'_>,
    completion: HistoricalCandidateIdentity<'_>,
    seeded_candidate: Option<HistoricalCandidateIdentity<'_>>,
) -> bool {
    final_candidate == completion
        && match seeded_candidate {
            Some(seed) => resolver_candidate == seed,
            None => resolver_candidate == completion,
        }
}

pub(super) fn verify_historical_seed_binding_git(
    store: &mut CollaborationStore,
    repo: &Path,
    key: &RecordId,
    completion: &CompletionSpec,
    wave_spec: &WaveSpec,
) -> Result<(), WaveError> {
    let wave_id = id(&completion.wave)?;
    let wave = super::super::load(store, &wave_id)?;
    if wave.phase != super::super::WavePhase::Accepted
        || wave.spec != *wave_spec
        || wave
            .candidate_snapshot
            .as_ref()
            .map(SourceSnapshotId::as_str)
            != Some(completion.source.as_str())
        || wave.candidate_commit.as_ref().map(CommitOid::as_str)
            != Some(completion.candidate_commit.as_str())
    {
        return Err(WaveError::Invalid(
            "historical seeded wave no longer matches its accepted completion".into(),
        ));
    }
    let Some(request_ref) = wave.resolution_request.as_ref() else {
        if wave.resolution_result.is_none() {
            return Ok(());
        }
        return Err(WaveError::Invalid(
            "historical synthesized request/result pair is incomplete".into(),
        ));
    };
    let result_ref = wave
        .resolution_result
        .as_ref()
        .ok_or_else(|| WaveError::Invalid("historical synthesized result is missing".into()))?;
    let Some(recipe) = super::super::recipe_json_for_wave(store, &wave)? else {
        return Err(WaveError::Invalid(
            "historical seeded recipe is missing".into(),
        ));
    };
    let proof = crate::resolution::read_retained_synthesized_result_for_refs(
        store,
        request_ref,
        result_ref,
    )?;
    let synthesis = crate::resolution::read_synthesized_attempt_result_for_refs(
        store,
        repo,
        request_ref,
        result_ref,
    )?;
    if proof.request.record() != synthesis.request.record()
        || proof.group_record != synthesis.group_record
        || proof.candidate_subject != synthesis.candidate.subject
        || proof.candidate_commit != synthesis.candidate.commit
        || proof.input_manifest.sha256 != synthesis.input_manifest.sha256
    {
        return Err(WaveError::Invalid(
            "historical retained synthesis proof differs from its Git-bound result".into(),
        ));
    }
    let seeded = recipe.get("seeded_conflict");
    let result_tree = archive::raw_commit_tree(repo, &proof.candidate_commit)?;
    if archive::snapshot_of_commit(repo, &proof.candidate_commit)?.id() != proof.candidate_subject
        || synthesis.candidate.tree != result_tree
        || proof.request.baseline().snapshot_id.as_str() != wave.spec.baseline
    {
        return Err(WaveError::Invalid(
            "historical synthesized candidate differs from its retained Git result".into(),
        ));
    }

    let completion_commit = CommitOid::parse(&completion.candidate_commit)?;
    let final_snapshot = archive::snapshot_of_commit(repo, &completion_commit)?.id();
    let final_tree = archive::raw_commit_tree(repo, &completion_commit)?;
    let final_candidate = HistoricalCandidateIdentity {
        subject: final_snapshot.as_str(),
        commit: completion_commit.as_str(),
        tree: final_tree.as_str(),
    };
    let completion_candidate = HistoricalCandidateIdentity {
        subject: &completion.source,
        commit: &completion.candidate_commit,
        tree: &completion.candidate_tree,
    };
    let resolver_candidate = HistoricalCandidateIdentity {
        subject: proof.candidate_subject.as_str(),
        commit: proof.candidate_commit.as_str(),
        tree: result_tree.as_str(),
    };
    let seeded_candidate = seeded
        .map(
            |seeded| -> Result<HistoricalCandidateIdentity<'_>, WaveError> {
                let seed = &seeded["seed_candidate"];
                Ok(HistoricalCandidateIdentity {
                    subject: seed["subject"].as_str().ok_or_else(|| {
                        WaveError::Invalid("historical seeded candidate subject".into())
                    })?,
                    commit: seed["commit"].as_str().ok_or_else(|| {
                        WaveError::Invalid("historical seeded candidate commit".into())
                    })?,
                    tree: seed["tree"].as_str().ok_or_else(|| {
                        WaveError::Invalid("historical seeded candidate tree".into())
                    })?,
                })
            },
        )
        .transpose()?;
    if !historical_synthesis_candidate_bindings_match(
        final_candidate,
        resolver_candidate,
        completion_candidate,
        seeded_candidate,
    ) {
        return Err(WaveError::Invalid(
            "historical synthesized candidate differs from its accepted Git result".into(),
        ));
    }

    let Some(seeded) = seeded else {
        // Direct attachment preserves the original Text composition source;
        // the accepted completion is instead bound to the settled resolver
        // result checked above.
        return Ok(());
    };
    let conflict_request = super::super::seeded_recipe_record_ref(seeded, "resolution_request")?;
    let conflict_source = super::super::seeded_recipe_record_ref(seeded, "composition_source")?;
    if &conflict_request != request_ref {
        return Err(WaveError::Invalid(
            "historical seeded request differs from its accepted wave".into(),
        ));
    }
    let binding = super::super::read_retained_conflict_request_binding(
        store,
        repo,
        &conflict_request,
        &conflict_source,
    )?;
    if binding.plan_payload.wave != wave.id.as_str()
        || binding.plan_payload.revision != wave.spec.revision
        || binding.plan_payload.selected != wave.spec.selected
    {
        return Err(WaveError::Invalid(
            "historical conflict plan differs from its accepted wave".into(),
        ));
    }
    if seeded["seed_candidate"]["tree"].as_str() != Some(result_tree.as_str()) {
        return Err(WaveError::Invalid(
            "historical seeded candidate tree differs from its retained commit".into(),
        ));
    }
    let expected = composer::expected_seeded_conflict_metadata(
        &binding,
        result_ref,
        &synthesis.request,
        &synthesis.candidate,
        &synthesis.input_manifest.sha256,
    );
    let expected: Value = serde_json::from_slice(&expected.to_canonical_bytes())?;
    if seeded != &expected {
        return Err(WaveError::Invalid(
            "historical seeded recipe differs from its exact conflict, result, or suffix".into(),
        ));
    }
    for reference in [
        request_ref.object.hex(),
        result_ref.object.hex(),
        proof.input_manifest.sha256,
        binding.request.object.hex(),
        binding.source.object.hex(),
        binding.plan.object.hex(),
    ] {
        require_completion_root(store, key, "object", &reference)?;
    }
    require_completion_root(store, key, "snapshot", proof.candidate_subject.as_str())?;
    for digest in proof
        .input_manifest
        .entries
        .iter()
        .filter_map(|entry| entry.sha256.as_deref())
    {
        require_completion_root(store, key, "object", digest)?;
    }
    Ok(())
}
