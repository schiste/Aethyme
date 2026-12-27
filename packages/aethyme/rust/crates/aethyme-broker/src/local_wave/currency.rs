//! Whether a wave and a resolution request are still current.

use super::*;

pub(super) fn current(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    wave: &Wave,
) -> Result<target::ControllerStatus, WaveError> {
    target::authorize(store, owner)?;
    let state = target::status(store, owner.target())?;
    if wave.spec.target != owner.target()
        || wave.spec.issuer != owner.issuer()
        || state.revision.as_ref().map(RecordId::as_str) != Some(wave.spec.revision.as_str())
        || !(matches!(
            state.phase,
            Phase::WaveFrozen | Phase::Composing | Phase::Verifying
        ) || (state.phase == Phase::WaitingForInput
            && state.resume_phase == Some(Phase::Verifying))
            || (wave.phase == WavePhase::OutcomeUnknown
                && matches!(
                    state.phase,
                    Phase::OutcomeUnknown | Phase::BlockedTargetDrift
                )))
    {
        return Err(WaveError::Stale);
    }
    if !active_identity(store.read_connection(), owner, wave)? {
        return Err(WaveError::Stale);
    }
    Ok(state)
}

fn active_identity(
    conn: &rusqlite::Connection,
    owner: &ControllerOwner,
    wave: &Wave,
) -> Result<bool, WaveError> {
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM local_waves WHERE wave=?1 AND target=?2 AND revision=?3 AND phase IN ('frozen','composing','verifying','outcome_unknown'))", params![wave.id.as_str(),owner.target(),wave.spec.revision], |r| r.get(0))?)
}

// Recheck the exact wave and observed controller generation under the write
// transaction. A stop based on a pre-dispatch read must not terminalize work
// that became composing while the caller was waiting for the database lock.
pub(super) fn guard_current(
    conn: &rusqlite::Connection,
    owner: &ControllerOwner,
    wave: &Wave,
    version: i64,
) -> Result<(), WaveError> {
    let phase = serde_json::to_value(wave.phase)?;
    let valid: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM local_targets t JOIN local_waves w ON w.target=t.target WHERE t.target=?1 AND t.issuer=?2 AND t.active_revision=?3 AND t.version=?4 AND w.wave=?5 AND w.phase=?6 AND w.phase IN ('frozen','composing','verifying','outcome_unknown'))", params![owner.target(),owner.issuer(),wave.spec.revision,version,wave.id.as_str(),phase.as_str()], |r| r.get(0))?;
    if !valid {
        return Err(WaveError::Stale);
    }
    Ok(())
}

/// Verify that a retained request still belongs to the latest eligible wave
/// before the controller prepares a charged resolution attempt. This checks
/// the request from its archived record, not from caller-provided trigger data.
///
/// This is public because the CLI controller lives in a separate crate and
/// must perform this check before charging or transitioning a resolver attempt.
pub fn require_current_resolution_request(
    store: &mut CollaborationStore,
    repo: &Path,
    owner: &ControllerOwner,
    wave_id: &RecordId,
    expected_version: i64,
    request_ref: &resolution::RecordRef,
) -> Result<(), WaveError> {
    let _archive_guard = archive_use(store)?;
    let _response_guard = crate::collaboration_sensitive::response_use(store)?;
    let _authority_guard = target::authorize(store, owner)?;
    require_current_resolution_request_under_guards(
        store,
        repo,
        owner,
        wave_id,
        expected_version,
        request_ref,
    )?;
    Ok(())
}
