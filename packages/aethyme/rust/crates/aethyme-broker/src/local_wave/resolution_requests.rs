//! Loading a source and raising a resolution request from it.

use super::*;

pub(crate) fn load_composition_source(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    repo: &Path,
    wave_id: &RecordId,
) -> Result<(Wave, Option<CompositionSource>), WaveError> {
    let _archive_guard = archive_use(store)?;
    let response_guard = crate::collaboration_sensitive::response_use(store)?;
    let observed = load(store, wave_id)?;
    let synthesized = if observed.resolution_result.is_some() {
        read_synthesized_wave_result(store, repo, &observed)?
    } else {
        None
    };
    let _authority_guard = target::authorize(store, owner)?;
    let wave = load(store, wave_id)?;
    if wave.resolution_request != observed.resolution_request
        || wave.resolution_result != observed.resolution_result
    {
        return Err(WaveError::Stale);
    }
    if let Some((synthesis, provenance)) = &synthesized {
        validate_synthesized_group_roots(store, &wave, synthesis, provenance)?;
    }
    let _state = current(store, owner, &wave)?;
    if wave.phase != WavePhase::Verifying {
        return Ok((wave, None));
    }
    let Some(reference) = &wave.composition_source else {
        // A wave composed by an older version has no durable exact context.
        // Keep it verifiable, but never manufacture a resolution request.
        return Ok((wave, None));
    };
    let bytes =
        archive::read_object_bounded(store, &reference.object, COMPOSITION_SOURCE_MAX_BYTES)?;
    let record = Record::decode(&bytes, &[&COMPOSITION_SOURCE_SCHEMA])
        .map_err(|error| WaveError::Invalid(format!("composition source record: {error}")))?;
    if record.id() != reference.id || record.canonical_bytes() != bytes {
        return Err(WaveError::Invalid(
            "composition source record digest".into(),
        ));
    }
    let payload: CompositionSourcePayload = serde_json::from_slice(&bytes)?;
    let source = source_from_payload(&payload, reference)?;
    let revision = id(&wave.spec.revision)?;
    let pinned = target::load_revision_under_response(store, &revision, &response_guard)?;
    validate_source_context(store, repo, owner, &wave, &pinned, &payload, &source)?;
    validate_composition_source_roots(store, &wave, &pinned, &source)?;
    Ok((wave, Some(source)))
}

pub(super) fn retain_resolution_request(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    revision: &RecordId,
    request: &resolution::ResolutionRequest,
    composition_request: &CompositionRequest,
    guards: RetentionGuards<'_>,
) -> Result<(), WaveError> {
    let mut snapshots = std::collections::BTreeMap::new();
    let mut add = |snapshot: &SourceSnapshotId| {
        snapshots.insert(snapshot.to_string(), snapshot.clone());
    };
    add(&request.baseline().snapshot_id);
    add(&request.accumulator().snapshot_id);
    for member in request.members().iter().chain(request.contents()) {
        add(&member.base);
        add(&member.result);
    }
    for contribution in composition_request
        .catalog
        .iter()
        .filter(|item| composition_request.deliveries.contains(&item.id))
    {
        let lineage = contribution
            .lineage
            .as_ref()
            .ok_or_else(|| WaveError::Invalid("resolution input lineage is missing".into()))?;
        let retained =
            archive::retained_contribution(store, lineage)?.ok_or(TargetError::Missing)?;
        add(&retained.base.snapshot_id);
        add(&retained.result.snapshot_id);
    }
    let snapshots = snapshots.into_values().collect::<Vec<_>>();
    let object = request.record().object;
    let retention = target::ArtifactRetentionPermit::new(
        store,
        owner,
        guards.archive,
        guards.response,
        guards.authority,
    )?;
    target::retain_artifacts_under_guards(store, revision, &snapshots, &[object], &retention)?;
    Ok(())
}

pub(super) fn attach_resolution_request(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    wave: &Wave,
    source: &CompositionSource,
    request: &resolution::RecordRef,
    version: i64,
    cancel: &AtomicBool,
) -> Result<Wave, WaveError> {
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    guard_current(&tx, owner, wave, version)?;
    // BEGIN IMMEDIATE may wait behind another writer. Cancellation is checked
    // again under that lock, at the request issuance boundary.
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    if tx.execute(
        "UPDATE local_waves SET resolution_request_record_id=?2, resolution_request_object=?3 WHERE wave=?1 AND target=?4 AND revision=?5 AND phase='verifying' AND candidate_snapshot=?6 AND candidate_commit=?7 AND recipe_object=?8 AND composition_source_record_id=?9 AND composition_source_object=?10 AND resolution_request_record_id IS NULL AND resolution_request_object IS NULL",
        params![
            wave.id.as_str(),
            request.id.as_str(),
            request.object.hex(),
            owner.target(),
            wave.spec.revision,
            wave.candidate_snapshot.as_ref().map(SourceSnapshotId::as_str),
            wave.candidate_commit.as_ref().map(CommitOid::as_str),
            wave.recipe_object.as_ref().map(ObjectDigest::hex),
            source.record.id.as_str(),
            source.record.object.hex(),
        ],
    )? != 1
    {
        return Err(WaveError::Stale);
    }
    tx.commit()?;
    load(store, &wave.id)
}

/// Attach one request to the exact current candidate wave. The request and
/// every source snapshot are rooted before the guarded row update; a stale
/// update can leave only harmless over-retention, never a discoverable stale
/// request.
pub(crate) fn raise_resolution_for_failed_checks(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    repo: &Path,
    wave_id: &RecordId,
    source: &CompositionSource,
    checks: &[FailedCheck],
    cancel: &AtomicBool,
) -> Result<Wave, WaveError> {
    if checks.is_empty() {
        return Err(WaveError::Invalid(
            "resolution request has no failed checks".into(),
        ));
    }
    let _archive_guard = archive_use(store)?;
    let response_guard = crate::collaboration_sensitive::response_use(store)?;
    let authority_guard = target::authorize(store, owner)?;
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    let wave = load(store, wave_id)?;
    let state = current(store, owner, &wave)?;
    if wave.phase != WavePhase::Verifying
        || wave.composition_source.as_ref() != Some(&source.record)
    {
        return Err(WaveError::Stale);
    }
    if wave.resolution_request.is_some() {
        return Ok(wave);
    }
    let revision = id(&wave.spec.revision)?;
    let pinned = target::load_revision_under_response(store, &revision, &response_guard)?;
    let payload = source_payload(
        &wave,
        &source.request,
        &source.composition,
        &source.requirements,
    )?;
    validate_source_context(store, repo, owner, &wave, &pinned, &payload, source)?;
    ensure_resolution_supported(store, &source.composition)?;
    let request = resolution::request_resolution(
        store,
        repo,
        &source.request,
        &source.composition,
        checks,
        &source.requirements,
        None,
    )?;
    match request.trigger() {
        resolution::Trigger::FailedChecks { candidate, checks }
            if Some(candidate) == wave.candidate_snapshot.as_ref() && !checks.is_empty() => {}
        _ => {
            return Err(WaveError::Invalid(
                "request is not bound to failed checks on this candidate".into(),
            ));
        }
    }
    let request_record = request.record();
    let decoded = resolution::read_record(store, request_record)?;
    if decoded.id() != request_record.id {
        return Err(WaveError::Invalid(
            "resolution request record identity".into(),
        ));
    }
    retain_resolution_request(
        store,
        owner,
        &revision,
        &request,
        &source.request,
        RetentionGuards {
            archive: &_archive_guard,
            response: &response_guard,
            authority: &authority_guard,
        },
    )?;
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    attach_resolution_request(
        store,
        owner,
        &wave,
        source,
        request_record,
        state.version,
        cancel,
    )
}
