//! Observing the target, recovering a dispatch and stopping.

use super::*;

/// Observe external movement without changing the frozen baseline or bypassing
/// provider policy. Duplicate observations consume no extra recheck allowance.
/// Repeated distinct movement reaches an explicit blocked target.
pub fn observe_target(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    wave_id: &RecordId,
    observed: &CommitOid,
) -> Result<Wave, WaveError> {
    let _authority = target::authorize(store, owner)?;
    let wave = load(store, wave_id)?;
    let state = current(store, owner, &wave)?;
    let baseline =
        archive::retained(store, &snapshot(&wave.spec.baseline)?)?.ok_or(TargetError::Missing)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    guard_current(&tx, owner, &wave, state.version)?;
    tx.execute("UPDATE local_waves SET drift_count = drift_count + ?3, last_observed_commit = ?2 WHERE wave = ?1 AND (last_observed_commit IS NULL OR last_observed_commit != ?2)", params![wave_id.as_str(), observed.as_str(), u32::from(baseline.commit != *observed)])?;
    let count: u32 = tx.query_row(
        "SELECT drift_count FROM local_waves WHERE wave = ?1",
        [wave_id.as_str()],
        |r| r.get(0),
    )?;
    if count > wave.spec.policy.drift_rechecks {
        let live = matches!(wave.phase, WavePhase::Composing | WavePhase::OutcomeUnknown);
        tx.execute("UPDATE local_waves SET phase=?2, detail='external target movement exceeded the frozen recheck allowance' WHERE wave=?1", params![wave_id.as_str(),if live { "outcome_unknown" } else { "target_drift" }])?;
        tx.execute("UPDATE local_targets SET phase='blocked_target_drift', resume_phase=NULL, version=version+1 WHERE target=?1 AND active_revision=?2", params![owner.target(),wave.spec.revision])?;
        for contribution in &wave.spec.selected {
            tx.execute("UPDATE local_target_dispositions SET status='blocked', detail='external target drift' WHERE revision=?1 AND contribution=?2", params![wave.spec.revision,contribution])?;
        }
    }
    tx.commit()?;
    load(store, wave_id)
}

/// Recover an interrupted compose dispatch conservatively. Git object writes
/// may have happened before the process died. This grants no fresh retry.
pub fn recover_dispatch(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    wave_id: &RecordId,
) -> Result<Wave, WaveError> {
    let _authority = target::authorize(store, owner)?;
    let wave = load(store, wave_id)?;
    target::authorize(store, owner)?;
    if wave.spec.target != owner.target() || wave.spec.issuer != owner.issuer() {
        return Err(WaveError::Stale);
    }
    if wave.phase != WavePhase::Composing {
        return Ok(wave);
    }
    let state = target::status(store, owner.target())?;
    let next = match state.phase {
        Phase::StopRequested | Phase::Stopped => "stop_requested",
        Phase::BlockedTargetDrift => "blocked_target_drift",
        _ => "outcome_unknown",
    };
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    guard_current(&tx, owner, &wave, state.version)?;
    tx.execute("UPDATE local_waves SET phase='outcome_unknown', detail='compose dispatch interrupted; reconcile retained output before retry' WHERE wave=?1 AND phase='composing'", [wave_id.as_str()])?;
    tx.execute("UPDATE local_targets SET phase=?3, resume_phase=NULL, version=version+1 WHERE target=?1 AND active_revision=?2", params![owner.target(),wave.spec.revision,next])?;
    tx.commit()?;
    load(store, wave_id)
}

/// Stop scheduling. A compose dispatch still in flight stays unknown and
/// active, retaining its sources. Stopped means no composer dispatch was live;
/// it makes no claim about an external verifier that this package never starts.
pub fn stop(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    wave_id: &RecordId,
) -> Result<Wave, WaveError> {
    let _authority = target::authorize(store, owner)?;
    let wave = load(store, wave_id)?;
    target::authorize(store, owner)?;
    let state = target::status(store, owner.target())?;
    if wave.spec.target != owner.target()
        || wave.spec.issuer != owner.issuer()
        || state.revision.as_ref().map(RecordId::as_str) != Some(wave.spec.revision.as_str())
    {
        return Err(WaveError::Stale);
    }
    commit_stop(store, owner, &wave, &state)
}

pub(super) fn commit_stop(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    wave: &Wave,
    state: &target::ControllerStatus,
) -> Result<Wave, WaveError> {
    let live = matches!(wave.phase, WavePhase::Composing | WavePhase::OutcomeUnknown);
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    guard_current(&tx, owner, wave, state.version)?;
    tx.execute(
        "UPDATE local_waves SET phase=?2, detail=?3 WHERE wave=?1",
        params![
            wave.id.as_str(),
            if live { "outcome_unknown" } else { "stopped" },
            if live {
                "stop requested; compose liveness or output unknown"
            } else {
                "scheduling stopped before further dispatch"
            }
        ],
    )?;
    tx.execute("UPDATE local_targets SET phase=?3, version=version+1 WHERE target=?1 AND active_revision=?2", params![owner.target(),wave.spec.revision,if live { "stop_requested" } else { "stopped" }])?;
    tx.commit()?;
    load(store, &wave.id)
}
