//! Attaching the result of a synthesis attempt.

use super::*;

/// Attach the exact settled async result to its still-current wave. This only
/// links unverified source and roots its inputs; it does not settle attempts,
/// change allowance, or authorize acceptance.
// These independent authority bindings stay explicit at the public boundary.
#[allow(clippy::too_many_arguments)]
pub fn attach_synthesized_attempt_result(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    repo: &Path,
    wave_id: &RecordId,
    expected_version: i64,
    request_ref: &resolution::RecordRef,
    token: &str,
    cancel: &AtomicBool,
) -> Result<Wave, WaveError> {
    let archive_guard = archive_use(store)?;
    let response_guard = crate::collaboration_sensitive::response_use(store)?;
    let observed = load(store, wave_id)?;
    if observed.resolution_request.as_ref() != Some(request_ref)
        || observed.spec.prior_completion.is_some()
        || observed.spec.target != owner.target()
        || observed.spec.issuer != owner.issuer()
    {
        return Err(WaveError::Stale);
    }

    let synthesis = resolution::read_synthesized_attempt_result_for_token_request(
        store,
        repo,
        token,
        request_ref,
    )?;
    if synthesis.status.request != *request_ref || synthesis.status.token != token {
        return Err(WaveError::Stale);
    }
    #[cfg(test)]
    check_synthesized_attach_guards(store);
    if let Some(existing) = &observed.resolution_result {
        if existing != &synthesis.group_record || observed.phase != WavePhase::Verifying {
            return Err(WaveError::Stale);
        }
        let (_, provenance) =
            read_synthesized_wave_result(store, repo, &observed)?.ok_or(WaveError::Stale)?;
        validate_synthesized_group_roots(store, &observed, &synthesis, &provenance)?;
        if cancel.load(Ordering::SeqCst) {
            return Err(WaveError::Stale);
        }
        let _authority_guard = target::authorize(store, owner)?;
        let status = target::status(store, owner.target())?;
        let latest_sequence: i64 = store.read_connection().query_row(
            "SELECT COALESCE(MAX(sequence),0) FROM local_waves WHERE target=?1 AND revision=?2",
            params![owner.target(), observed.spec.revision],
            |row| row.get(0),
        )?;
        if Some(status.version) != expected_version.checked_add(1)
            || status.revision.as_ref().map(RecordId::as_str)
                != Some(observed.spec.revision.as_str())
            || latest_sequence != observed.spec.sequence
            || !(status.phase == Phase::Verifying
                || (status.phase == Phase::WaitingForInput
                    && status.resume_phase == Some(Phase::Verifying)))
        {
            return Err(WaveError::Stale);
        }
        return Ok(observed);
    }

    require_current_resolution_request(store, repo, owner, wave_id, expected_version, request_ref)?;
    let mut prospective = observed.clone();
    prospective.phase = WavePhase::Verifying;
    prospective.candidate_snapshot = Some(synthesis.candidate.subject.clone());
    prospective.candidate_commit = Some(synthesis.candidate.commit.clone());
    prospective.resolution_result = Some(synthesis.group_record.clone());
    let (_, provenance) =
        read_synthesized_wave_result(store, repo, &prospective)?.ok_or(WaveError::Stale)?;

    let authority_guard = target::authorize(store, owner)?;
    let pinned = target::load_revision_under_response(
        store,
        &id(&observed.spec.revision)?,
        &response_guard,
    )?;
    if pinned.target != owner.target() || pinned.issuer != owner.issuer() {
        return Err(WaveError::Stale);
    }
    let mut snapshots = BTreeMap::new();
    let mut add_snapshot = |snapshot: &SourceSnapshotId| {
        snapshots.insert(snapshot.to_string(), snapshot.clone());
    };
    add_snapshot(&synthesis.request.baseline().snapshot_id);
    add_snapshot(&synthesis.request.accumulator().snapshot_id);
    add_snapshot(&synthesis.candidate.subject);
    for member in synthesis
        .request
        .contents()
        .iter()
        .chain(synthesis.request.members())
    {
        add_snapshot(&member.base);
        add_snapshot(&member.result);
    }
    for input in &provenance.inputs {
        add_snapshot(&snapshot(&input.base_snapshot)?);
        add_snapshot(&snapshot(&input.result_snapshot)?);
    }
    let snapshots = snapshots.into_values().collect::<Vec<_>>();
    let mut objects = BTreeMap::new();
    for digest in [
        synthesis.status.request.object,
        synthesis.group_record.object,
        object(&synthesis.input_manifest.sha256)?,
    ] {
        objects.insert(digest.hex(), digest);
    }
    for entry in &synthesis.input_manifest.entries {
        if let Some(content) = &entry.sha256 {
            let digest = object(content)?;
            objects.insert(digest.hex(), digest);
        }
    }
    let objects = objects.into_values().collect::<Vec<_>>();
    let retention = target::ArtifactRetentionPermit::new(
        store,
        owner,
        &archive_guard,
        &response_guard,
        &authority_guard,
    )?;
    target::retain_artifacts_under_guards(store, &pinned.id, &snapshots, &objects, &retention)?;
    #[cfg(test)]
    check_synthesized_attach_guards(store);

    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    let (version, target_phase, resume_phase, active_revision): (i64, String, Option<String>, Option<String>) = tx
        .query_row(
            "SELECT version,phase,resume_phase,active_revision FROM local_targets WHERE target=?1 AND issuer=?2",
            params![owner.target(), owner.issuer()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
    struct AttachedWaveState {
        phase: String,
        request_id: Option<String>,
        request_object: Option<String>,
        result_id: Option<String>,
        result_object: Option<String>,
        candidate: Option<String>,
        commit: Option<String>,
    }
    let attached_wave = tx.query_row(
        "SELECT phase,resolution_request_record_id,resolution_request_object,
                resolution_result_record_id,resolution_result_object,candidate_snapshot,candidate_commit
         FROM local_waves WHERE wave=?1 AND target=?2 AND revision=?3 AND sequence=?4",
        params![wave_id.as_str(), owner.target(), observed.spec.revision, observed.spec.sequence],
        |row| {
            Ok(AttachedWaveState {
                phase: row.get(0)?,
                request_id: row.get(1)?,
                request_object: row.get(2)?,
                result_id: row.get(3)?,
                result_object: row.get(4)?,
                candidate: row.get(5)?,
                commit: row.get(6)?,
            })
        },
    )?;
    if version != expected_version
        || active_revision.as_deref() != Some(observed.spec.revision.as_str())
        || attached_wave.request_id.as_deref() != Some(request_ref.id.as_str())
        || attached_wave.request_object.as_deref() != Some(request_ref.object.hex().as_str())
        || attached_wave.result_id.is_some()
        || attached_wave.result_object.is_some()
        || attached_wave.candidate.as_deref()
            != observed
                .candidate_snapshot
                .as_ref()
                .map(SourceSnapshotId::as_str)
        || attached_wave.commit.as_deref()
            != observed.candidate_commit.as_ref().map(CommitOid::as_str)
        || attached_wave.phase
            != serde_json::to_value(observed.phase)?
                .as_str()
                .unwrap_or_default()
    {
        return Err(WaveError::Stale);
    }
    let latest_sequence: i64 = tx.query_row(
        "SELECT COALESCE(MAX(sequence),0) FROM local_waves WHERE target=?1 AND revision=?2",
        params![owner.target(), observed.spec.revision],
        |row| row.get(0),
    )?;
    if latest_sequence != observed.spec.sequence {
        return Err(WaveError::Stale);
    }
    let allowed_target = match observed.phase {
        WavePhase::Blocked => target_phase == "idle" && resume_phase.is_none(),
        WavePhase::Verifying => {
            target_phase == "verifying"
                || (target_phase == "waiting_for_input"
                    && resume_phase.as_deref() == Some("verifying"))
        }
        _ => false,
    };
    if !allowed_target {
        return Err(WaveError::Stale);
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    if tx.execute(
        "UPDATE local_waves SET phase='verifying',candidate_snapshot=?2,candidate_commit=?3,
                resolution_result_record_id=?4,resolution_result_object=?5,
                detail='synthesized candidate awaits fresh verification'
         WHERE wave=?1 AND phase=?6 AND resolution_result_record_id IS NULL
           AND resolution_result_object IS NULL AND resolution_request_record_id=?7
           AND resolution_request_object=?8",
        params![
            wave_id.as_str(),
            synthesis.candidate.subject.as_str(),
            synthesis.candidate.commit.as_str(),
            synthesis.group_record.id.as_str(),
            synthesis.group_record.object.hex(),
            attached_wave.phase,
            request_ref.id.as_str(),
            request_ref.object.hex(),
        ],
    )? != 1
    {
        return Err(WaveError::Stale);
    }
    if tx.execute(
        "UPDATE local_targets SET phase='verifying',resume_phase=NULL,version=version+1
         WHERE target=?1 AND issuer=?2 AND active_revision=?3 AND version=?4 AND phase=?5",
        params![
            owner.target(),
            owner.issuer(),
            observed.spec.revision,
            expected_version,
            target_phase,
        ],
    )? != 1
    {
        return Err(WaveError::Stale);
    }
    if observed.phase == WavePhase::Blocked {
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
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(WaveError::Stale);
    }
    tx.commit()?;
    load(store, wave_id)
}
