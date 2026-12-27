//! Composing after a synthesized conflict.

use super::*;

/// Rebuild a frozen conflict from one strict, unverified resolver result and
/// the exact original-order suffix. Partial-prefix results cannot be attached
/// through the ordinary synthesized-result path. This function instead
/// rechecks the current blocked wave's exact request and source under archive,
/// response, and owner-authority guards, then builds and retains the complete
/// candidate. The caller must atomically link the settled result and complete
/// candidate with a current-wave CAS after this returns.
pub(crate) fn compose_after_synthesized_conflict(
    store: &mut CollaborationStore,
    repo: &Path,
    owner: &crate::local_target::ControllerOwner,
    wave_id: &RecordId,
    expected_version: i64,
    binding: &crate::local_wave::CurrentConflictRequestBinding,
    result: &crate::resolution::RecordRef,
) -> Result<Composition, ComposeError> {
    let retained_binding = crate::local_wave::read_retained_conflict_request_binding(
        store,
        repo,
        &binding.request,
        &binding.source,
    )
    .map_err(|error| ComposeError::InvalidRequest(format!("frozen conflict binding: {error}")))?;
    if retained_binding != *binding {
        return Err(ComposeError::InvalidRequest(
            "frozen conflict binding changed".into(),
        ));
    }
    if binding.plan_payload.prior_completion.is_some() {
        return Err(ComposeError::InvalidRequest(
            "synthesized conflict recomposition does not support prior completion".into(),
        ));
    }

    let (request, revisions) = composition_request_from_conflict_plan(&binding.plan_payload)?;
    if !request.accepted.is_empty() {
        return Err(ComposeError::InvalidRequest(
            "synthesized conflict recomposition does not support accepted baselines".into(),
        ));
    }
    if request.deliveries != binding.plan_payload.selected {
        return Err(ComposeError::InvalidRequest(
            "frozen selected IDs differ from the composition request".into(),
        ));
    }
    validate_conflict_profile_pins(&binding.plan_payload)?;

    let archive_guard = crate::collaboration_gc::archive_use(store)
        .map_err(|source| io(&crate::collaboration_gc::lock_path(store), source))?;
    let _response_guard = crate::collaboration_sensitive::response_use(store)
        .map_err(|error| ComposeError::InvalidRequest(format!("response retention: {error}")))?;
    let _authority_guard = crate::local_target::authorize(store, owner)
        .map_err(|error| ComposeError::InvalidRequest(format!("wave authority: {error}")))?;
    let wave = crate::local_wave::load(store, wave_id)
        .map_err(|error| ComposeError::InvalidRequest(format!("current wave: {error}")))?;
    validate_current_conflict_wave_links(&wave, wave_id, owner, binding)
        .map_err(|error| ComposeError::InvalidRequest(error.into()))?;

    let synthesis = crate::resolution::read_synthesized_attempt_result_for_refs(
        store,
        repo,
        &binding.request,
        result,
    )
    .map_err(|error| ComposeError::InvalidRequest(format!("synthesized result: {error}")))?;
    let status = crate::local_target::status(store, owner.target())
        .map_err(|error| ComposeError::InvalidRequest(format!("target status: {error}")))?;
    let latest_sequence: i64 = store
        .read_connection()
        .query_row(
            "SELECT COALESCE(MAX(sequence), 0) FROM local_waves WHERE target=?1 AND revision=?2",
            rusqlite::params![owner.target(), wave.spec.revision],
            |row| row.get(0),
        )
        .map_err(|error| ComposeError::InvalidRequest(format!("latest wave sequence: {error}")))?;
    let released: bool = store
        .read_connection()
        .query_row(
            "SELECT released FROM local_target_revisions WHERE revision=?1",
            [&wave.spec.revision],
            |row| row.get(0),
        )
        .map_err(|error| ComposeError::InvalidRequest(format!("target revision: {error}")))?;
    validate_current_blocked_conflict_wave(
        &wave,
        expected_version,
        &status,
        latest_sequence,
        released,
        binding,
    )
    .map_err(|error| ComposeError::InvalidRequest(error.into()))?;
    validate_current_conflict_result(&wave, binding, result, &synthesis, &request)
        .map_err(|error| ComposeError::InvalidRequest(error.into()))?;

    let prefix_len = synthesis
        .request
        .contents()
        .len()
        .checked_add(1)
        .ok_or_else(|| ComposeError::InvalidRequest("synthesized prefix length overflow".into()))?;
    if prefix_len > binding.plan_payload.order.len() {
        return Err(ComposeError::InvalidRequest(
            "synthesized conflict prefix exceeds the frozen full order".into(),
        ));
    }
    if prefix_len == binding.plan_payload.order.len() {
        return Err(ComposeError::InvalidRequest(
            "synthesized conflict has an empty suffix; attach it directly for fresh verification"
                .into(),
        ));
    }
    let seed = SeededConflict {
        binding,
        result,
        synthesis: &synthesis,
        prefix_len,
    };
    let composition = compose_inner_under_archive_guard(
        store,
        repo,
        &request,
        CompositionInputs {
            deliveries: &request.deliveries,
            recomposition: None,
            revision_bindings: revisions.as_ref(),
            seeded_conflict: Some(&seed),
        },
        None,
        &mut MergeProfile {
            engine: None,
            observations: Vec::new(),
            text_merges: 0,
            accepted_baseline: None,
        },
        &archive_guard,
    )?;
    if let CompositionOutcome::Candidate(candidate) = &composition.outcome {
        let recipe = composition.recipe.as_ref().ok_or_else(|| {
            ComposeError::InvalidRequest("tail candidate has no immutable recipe".into())
        })?;
        let revision = RecordId::parse(&wave.spec.revision)
            .map_err(|error| ComposeError::InvalidRequest(error.to_string()))?;
        let retention = crate::local_target::ArtifactRetentionPermit::new(
            store,
            owner,
            &archive_guard,
            &_response_guard,
            &_authority_guard,
        )
        .map_err(|error| ComposeError::CandidateRetention(error.to_string()))?;
        retain_seeded_conflict_artifacts(
            store,
            &revision,
            SeededConflictArtifacts {
                binding,
                result,
                synthesis: &synthesis,
                candidate,
                recipe,
            },
            &retention,
        )?;
    }
    Ok(composition)
}

fn retain_seeded_conflict_artifacts(
    store: &mut CollaborationStore,
    revision: &RecordId,
    artifacts: SeededConflictArtifacts<'_>,
    retention: &crate::local_target::ArtifactRetentionPermit<'_>,
) -> Result<(), ComposeError> {
    let SeededConflictArtifacts {
        binding,
        result,
        synthesis,
        candidate,
        recipe,
    } = artifacts;
    let mut snapshots = BTreeMap::new();
    let mut add_snapshot = |snapshot: &SourceSnapshotId| {
        snapshots.insert(snapshot.to_string(), snapshot.clone());
    };
    add_snapshot(&synthesis.request.baseline().snapshot_id);
    add_snapshot(&synthesis.request.accumulator().snapshot_id);
    add_snapshot(&synthesis.candidate.subject);
    add_snapshot(&candidate.subject);
    for entry in &synthesis.input_manifest.entries {
        add_snapshot(&entry.snapshot);
    }
    for item in &binding.plan_payload.order {
        for value in [&item.base_snapshot, &item.result_snapshot] {
            let snapshot = SourceSnapshotId::parse(value)
                .map_err(|error| ComposeError::InvalidRequest(error.to_string()))?;
            add_snapshot(&snapshot);
        }
    }

    let mut objects = BTreeMap::new();
    for object in [
        binding.request.object,
        binding.source.object,
        binding.plan.object,
        result.object,
        recipe.object,
        parse_sha256_object_digest(&synthesis.input_manifest.sha256)?,
    ] {
        objects.insert(object.hex(), object);
    }
    for entry in &synthesis.input_manifest.entries {
        if let Some(digest) = &entry.sha256 {
            let object = parse_sha256_object_digest(digest)?;
            objects.insert(object.hex(), object);
        }
    }

    crate::local_target::retain_artifacts_under_guards(
        store,
        revision,
        &snapshots.into_values().collect::<Vec<_>>(),
        &objects.into_values().collect::<Vec<_>>(),
        retention,
    )
    .map_err(|error| ComposeError::CandidateRetention(error.to_string()))
}
