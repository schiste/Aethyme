//! Completing a controlled target.

use super::*;

impl CompletionSpec {
    pub(super) fn record(&self) -> Result<Record, ControllerError> {
        Record::decode(
            &serde_json::to_vec(&json!({"schema": SCHEMA.name,"spec":self}))?,
            &[&SCHEMA],
        )
        .map_err(|error| ControllerError::Canonical(error.to_string()))
    }
}

/// Finish an exact wave after the existing external verifier and provider APIs
/// supply a private grant. This re-observes present acceptance and producer
/// trust, and holds their guards through one atomic durable state commit.
/// Public target transitions still refuse to manufacture acceptance states.
/// Invoke after any requested generation preparation that also consumes the
/// grant: those APIs currently require the verifying phase.
pub fn complete(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    wave_id: &RecordId,
    grant: &QualifiedAcceptance<'_>,
) -> Result<CompletionSpec, ControllerError> {
    complete_inner(store, owner, broker, carrier, wave_id, grant, None)
}

fn completion_prior_members(
    store: &mut CollaborationStore,
    repo: &Path,
    owner: &ControllerOwner,
    active: &wave::Wave,
) -> Result<Vec<String>, ControllerError> {
    let revision = target::load_revision(
        store,
        &RecordId::parse(&active.spec.revision).map_err(|_| ControllerError::Mismatch)?,
    )?;
    let Some(binding) = wave::prior_completion::load(store, owner, active, &revision)? else {
        return Ok(Vec::new());
    };
    binding.validate_retained_completion(store)?;
    binding.validate_git_binding(store, repo)?;
    Ok(binding.previous_members().to_vec())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn complete_inner(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    wave_id: &RecordId,
    grant: &QualifiedAcceptance<'_>,
    control: Option<(i64, &std::sync::atomic::AtomicBool)>,
) -> Result<CompletionSpec, ControllerError> {
    control_check(control)?;
    let _authority = target::authorize(store, owner)?;
    let _archive = archive_use(store)?;
    let current = acceptance::current_guard(store, owner, broker, carrier, grant)?;
    let state = target::status(store, owner.target())?;
    let active = wave::load(store, wave_id)?;
    let receipt = grant.receipt();
    let intent_id = RecordId::parse(&receipt.spec.intent).map_err(|_| ControllerError::Mismatch)?;
    let intent = crate::local_source_transport::load(store, &intent_id)?;
    let source = active
        .candidate_snapshot
        .as_ref()
        .ok_or(ControllerError::Mismatch)?;
    let commit = active
        .candidate_commit
        .as_ref()
        .ok_or(ControllerError::Mismatch)?;
    let _retained = archive::retained(store, source)?.ok_or(ControllerError::Mismatch)?;
    if state.phase != Phase::Verifying
        || state.revision.as_ref().map(RecordId::as_str) != Some(active.spec.revision.as_str())
        || active.phase != WavePhase::Verifying
        || active.spec.target != owner.target()
        || active.spec.issuer != owner.issuer()
        || receipt.spec.decision != acceptance::ProviderDecision::Accepted
        || intent.spec.wave != wave_id.as_str()
        || receipt.spec.revision != active.spec.revision
        || receipt.spec.source != source.as_str()
        || receipt.spec.candidate_commit != commit.as_str()
        || receipt.spec.accepted_tree.as_deref() != Some(receipt.spec.candidate_tree.as_str())
    {
        return Err(ControllerError::Mismatch);
    }
    let spec = CompletionSpec {
        target: owner.target().into(),
        revision: active.spec.revision.clone(),
        epoch: owner.authority_epoch().as_str().into(),
        wave: wave_id.to_string(),
        source: source.to_string(),
        candidate_commit: commit.as_str().into(),
        candidate_tree: receipt.spec.candidate_tree.clone(),
        qualification: grant.id().to_string(),
        acceptance_receipt: receipt.id.to_string(),
        accepted_commit: receipt
            .spec
            .accepted_commit
            .clone()
            .ok_or(ControllerError::Mismatch)?,
        accepted_tree: receipt
            .spec
            .accepted_tree
            .clone()
            .ok_or(ControllerError::Mismatch)?,
    };
    let record = spec.record()?;
    let prior_members =
        completion_prior_members(store, broker.repo_handle().root(), owner, &active)?;
    let object = archive::put_object(store, &record.canonical_bytes())?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE local_targets SET phase='publication_confirmed',resume_phase=NULL,version=version+1 WHERE target=?1 AND active_revision=?2 AND phase='verifying' AND version=?3",
        params![owner.target(),active.spec.revision,state.version],
    )?;
    if changed != 1 {
        return Err(ControllerError::Mismatch);
    }
    if tx.execute(
        "UPDATE local_waves SET phase='accepted',detail=?2 WHERE wave=?1 AND phase='verifying'",
        params![wave_id.as_str(), record.id().as_str()],
    )? != 1
    {
        return Err(ControllerError::Mismatch);
    }
    for member in &active.spec.selected {
        if prior_members.contains(member) {
            let delivered:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM local_target_dispositions WHERE revision=?1 AND contribution=?2 AND status='delivered')",params![active.spec.revision,member],|r|r.get(0))?;
            if !delivered {
                return Err(ControllerError::Mismatch);
            }
            continue;
        }
        if tx.execute("UPDATE local_target_dispositions SET status='delivered',detail=?3 WHERE revision=?1 AND contribution=?2 AND status='in_wave'", params![active.spec.revision,member,record.id().as_str()])? != 1 {
            return Err(ControllerError::Mismatch);
        }
    }
    tx.execute("INSERT INTO local_controller_completions(id,wave,revision,target,body) VALUES(?1,?2,?3,?4,?5)", params![record.id().as_str(),wave_id.as_str(),active.spec.revision,owner.target(),record.canonical_bytes()])?;
    // Keep complete provenance independently of later revision release.
    tx.execute("INSERT INTO local_controller_completion_roots(completion,kind,reference) SELECT ?1,kind,reference FROM local_target_roots WHERE revision=?2", params![record.id().as_str(),active.spec.revision])?;
    for (kind, reference) in [
        ("snapshot", source.as_str()),
        ("object", object.hex().as_str()),
    ] {
        tx.execute(
            "INSERT OR IGNORE INTO local_controller_completion_roots VALUES(?1,?2,?3)",
            params![record.id().as_str(), kind, reference],
        )?;
    }
    current.check_clock()?;
    control_check(control)?;
    tx.commit()?;
    Ok(spec)
}
