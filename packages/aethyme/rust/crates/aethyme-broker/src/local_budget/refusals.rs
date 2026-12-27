//! Refusals that hold before a reservation changes.

use super::*;

pub(super) fn reject_overrun(conn: &Connection) -> Result<(), BudgetError> {
    let overrun: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_budget_reservations WHERE observed_overrun IS NOT NULL)",
        [],
        |row| row.get(0),
    )?;
    if overrun {
        return Err(BudgetError::Capacity("unreconciled overrun"));
    }

    Ok(())
}

pub(super) fn reject_generic_resolution(kind: WorkKind) -> Result<(), BudgetError> {
    if kind == WorkKind::Resolution {
        return Err(BudgetError::ResolutionRoute);
    }
    Ok(())
}

pub(super) fn current(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    wave_id: &RecordId,
    kind: WorkKind,
) -> Result<(wave::Wave, target::ControllerStatus), BudgetError> {
    target::authorize(store, owner)?;
    let w = wave::load(store, wave_id)?;
    let s = target::status(store, owner.target())?;
    if w.spec.target != owner.target()
        || w.spec.issuer != owner.issuer()
        || s.revision.as_ref().map(RecordId::as_str) != Some(w.spec.revision.as_str())
    {
        return Err(BudgetError::Stale);
    }
    let phase_ok = match kind {
        WorkKind::Composition => w.phase == WavePhase::Frozen && s.phase == Phase::WaveFrozen,
        WorkKind::Verification => {
            w.phase == WavePhase::Verifying
                && (s.phase == Phase::Verifying
                    || (s.phase == Phase::WaitingForInput
                        && s.resume_phase == Some(Phase::Verifying)))
        }
        WorkKind::OptionalAnalysis => {
            matches!(w.phase, WavePhase::Frozen | WavePhase::Verifying)
                && !matches!(
                    s.phase,
                    Phase::StopRequested
                        | Phase::Stopped
                        | Phase::BlockedTargetDrift
                        | Phase::OutcomeUnknown
                )
        }
        WorkKind::Recovery => true,
        WorkKind::Resolution => false,
    };
    if !phase_ok {
        return Err(BudgetError::Stale);
    }
    Ok((w, s))
}
