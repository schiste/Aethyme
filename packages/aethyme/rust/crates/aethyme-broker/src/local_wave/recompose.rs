//! Composing again after a synthesized conflict.

use super::*;

pub fn recompose_synthesized_conflict(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    repo: &Path,
    wave_id: &RecordId,
    expected_version: i64,
    result_ref: &resolution::RecordRef,
    cancel: &AtomicBool,
) -> Result<Wave, WaveError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    let observed = load(store, wave_id)?;
    let request_ref = observed
        .resolution_request
        .as_ref()
        .ok_or(WaveError::Stale)?;
    let binding = current_conflict_request_binding(
        store,
        repo,
        owner,
        wave_id,
        expected_version,
        request_ref,
    )?;
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    let composition = composer::compose_after_synthesized_conflict(
        store,
        repo,
        owner,
        wave_id,
        expected_version,
        &binding,
        result_ref,
    )?;
    let candidate = composition.outcome.candidate().ok_or_else(|| {
        WaveError::Invalid("synthesized conflict suffix did not produce a candidate".into())
    })?;
    if composition.recipe.is_none() {
        return Err(WaveError::Invalid(
            "synthesized conflict candidate has no recipe".into(),
        ));
    }
    if candidate.mode != CompositionMode::Hybrid {
        return Err(WaveError::Invalid(
            "synthesized conflict continuation must preserve hybrid provenance".into(),
        ));
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }

    let _archive_guard = archive_use(store)?;
    let response_guard = crate::collaboration_sensitive::response_use(store)?;
    let authority_guard = target::authorize(store, owner)?;
    let current_wave = load(store, wave_id)?;
    if current_wave != observed {
        return Err(WaveError::Stale);
    }
    let revision = id(&observed.spec.revision)?;
    let pinned = target::load_revision_under_response(store, &revision, &response_guard)?;
    let status = target::status(store, owner.target())?;
    let latest_sequence: i64 = store.read_connection().query_row(
        "SELECT COALESCE(MAX(sequence),0) FROM local_waves WHERE target=?1 AND revision=?2",
        params![owner.target(), observed.spec.revision],
        |row| row.get(0),
    )?;
    let released: bool = store.read_connection().query_row(
        "SELECT released FROM local_target_revisions WHERE revision=?1",
        [revision.as_str()],
        |row| row.get(0),
    )?;
    if pinned.target != owner.target()
        || pinned.issuer != owner.issuer()
        || pinned.spec.baseline != observed.spec.baseline
        || pinned.spec.selected != observed.spec.selected
        || status.version != expected_version
        || status.revision.as_ref() != Some(&revision)
        || status.phase != Phase::Idle
        || status.resume_phase.is_some()
        || latest_sequence != observed.spec.sequence
        || released
        || observed.phase != WavePhase::Blocked
        || observed.spec.target != owner.target()
        || observed.spec.issuer != owner.issuer()
        || observed.spec.prior_completion.is_some()
        || observed.resolution_request.as_ref() != Some(&binding.request)
        || observed.composition_source.as_ref() != Some(&binding.source)
        || observed.resolution_result.is_some()
        || observed.candidate_snapshot.is_some()
        || observed.candidate_commit.is_some()
        || observed.recipe_object.is_some()
        || observed.spec.selected != binding.plan_payload.selected
    {
        return Err(WaveError::Stale);
    }
    let request = request_from_payload(&binding.plan_payload.request)?;
    let requirements = binding
        .plan_payload
        .requirements
        .iter()
        .map(|requirement| RequirementRef {
            id: requirement.id.clone(),
            path: requirement.path.clone(),
        })
        .collect::<Vec<_>>();
    let source_ref = write_source_record(store, &observed, &request, &composition, &requirements)?;
    let source = CompositionSource {
        record: source_ref.clone(),
        request,
        composition,
        requirements,
    };
    retain_composition_source(
        store,
        owner,
        &revision,
        &source_ref,
        &source,
        &pinned,
        RetentionGuards {
            archive: &_archive_guard,
            response: &response_guard,
            authority: &authority_guard,
        },
    )?;

    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    let source_candidate = source
        .composition
        .outcome
        .candidate()
        .ok_or_else(|| WaveError::Invalid("composition source lost its candidate".into()))?;
    let recipe = source
        .composition
        .recipe
        .as_ref()
        .ok_or_else(|| WaveError::Invalid("composition source lost its recipe".into()))?;
    let wave_body = Record::decode(
        &serde_json::to_vec(&serde_json::json!({"schema": SCHEMA_NAME, "spec": observed.spec}))?,
        &[&SCHEMA],
    )
    .map_err(|error| WaveError::Invalid(error.to_string()))?;
    if wave_body.id() != *wave_id {
        return Err(WaveError::Invalid(
            "current wave body identity changed".into(),
        ));
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (target_version, target_phase, resume_phase, active_revision): (
        i64,
        String,
        Option<String>,
        Option<String>,
    ) = tx.query_row(
        "SELECT version,phase,resume_phase,active_revision FROM local_targets WHERE target=?1 AND issuer=?2",
        params![owner.target(), owner.issuer()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let blocked_wave: CurrentBlockedWaveProjection = tx.query_row(
        "SELECT body,phase,resolution_request_record_id,resolution_request_object,
                composition_source_record_id,composition_source_object,
                resolution_result_record_id,resolution_result_object,
                candidate_snapshot,candidate_commit,recipe_object
         FROM local_waves WHERE wave=?1 AND target=?2 AND revision=?3 AND sequence=?4",
        params![
            wave_id.as_str(),
            owner.target(),
            observed.spec.revision,
            observed.spec.sequence
        ],
        |row| {
            Ok(CurrentBlockedWaveProjection {
                body: row.get(0)?,
                phase: row.get(1)?,
                request_id: row.get(2)?,
                request_object: row.get(3)?,
                source_id: row.get(4)?,
                source_object: row.get(5)?,
                result_id: row.get(6)?,
                result_object: row.get(7)?,
                candidate_snapshot: row.get(8)?,
                candidate_commit: row.get(9)?,
                recipe_object: row.get(10)?,
            })
        },
    )?;
    let current_record = Record::decode(&blocked_wave.body, &[&SCHEMA])
        .map_err(|error| WaveError::Invalid(format!("current wave record: {error}")))?;
    if current_record.id() != *wave_id
        || current_record.canonical_bytes() != blocked_wave.body
        || blocked_wave.body != wave_body.canonical_bytes()
        || target_version != expected_version
        || target_phase != "idle"
        || resume_phase.is_some()
        || active_revision.as_deref() != Some(revision.as_str())
        || blocked_wave.phase != "blocked"
        || blocked_wave.request_id.as_deref() != Some(binding.request.id.as_str())
        || blocked_wave.request_object.as_deref() != Some(binding.request.object.hex().as_str())
        || blocked_wave.source_id.as_deref() != Some(binding.source.id.as_str())
        || blocked_wave.source_object.as_deref() != Some(binding.source.object.hex().as_str())
        || blocked_wave.result_id.is_some()
        || blocked_wave.result_object.is_some()
        || blocked_wave.candidate_snapshot.is_some()
        || blocked_wave.candidate_commit.is_some()
        || blocked_wave.recipe_object.is_some()
        || cancel.load(Ordering::SeqCst)
    {
        return Err(WaveError::Stale);
    }
    let latest_sequence: i64 = tx.query_row(
        "SELECT COALESCE(MAX(sequence),0) FROM local_waves WHERE target=?1 AND revision=?2",
        params![owner.target(), observed.spec.revision],
        |row| row.get(0),
    )?;
    let released: bool = tx.query_row(
        "SELECT released FROM local_target_revisions WHERE revision=?1",
        [revision.as_str()],
        |row| row.get(0),
    )?;
    if latest_sequence != observed.spec.sequence || released {
        return Err(WaveError::Stale);
    }
    if tx.execute(
        "UPDATE local_waves SET phase='verifying',candidate_snapshot=?2,candidate_commit=?3,
                recipe_object=?4,composition_source_record_id=?5,composition_source_object=?6,
                resolution_result_record_id=?7,resolution_result_object=?8,
                detail='synthesized conflict suffix awaits fresh verification'
         WHERE wave=?1 AND target=?9 AND revision=?10 AND sequence=?11 AND phase='blocked'
           AND resolution_request_record_id=?12 AND resolution_request_object=?13
           AND composition_source_record_id=?14 AND composition_source_object=?15
           AND resolution_result_record_id IS NULL AND resolution_result_object IS NULL
           AND candidate_snapshot IS NULL AND candidate_commit IS NULL AND recipe_object IS NULL",
        params![
            wave_id.as_str(),
            source_candidate.subject.as_str(),
            source_candidate.commit.as_str(),
            recipe.object.hex(),
            source_ref.id.as_str(),
            source_ref.object.hex(),
            result_ref.id.as_str(),
            result_ref.object.hex(),
            owner.target(),
            observed.spec.revision,
            observed.spec.sequence,
            binding.request.id.as_str(),
            binding.request.object.hex(),
            binding.source.id.as_str(),
            binding.source.object.hex(),
        ],
    )? != 1
    {
        return Err(WaveError::Stale);
    }
    if tx.execute(
        "UPDATE local_targets SET phase='verifying',resume_phase=NULL,version=version+1
         WHERE target=?1 AND issuer=?2 AND active_revision=?3 AND version=?4
           AND phase='idle' AND resume_phase IS NULL",
        params![
            owner.target(),
            owner.issuer(),
            revision.as_str(),
            expected_version
        ],
    )? != 1
    {
        return Err(WaveError::Stale);
    }
    for selected in &observed.spec.selected {
        if tx.execute(
            "UPDATE local_target_dispositions SET status='in_wave',detail=NULL
             WHERE revision=?1 AND contribution=?2 AND status='blocked'",
            params![observed.spec.revision, selected],
        )? != 1
        {
            return Err(WaveError::Stale);
        }
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    tx.commit()?;
    load(store, wave_id)
}
