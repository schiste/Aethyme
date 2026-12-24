//! The clock and the dispatch deadline.

use super::*;

pub(super) fn clock() -> Result<i64, ControllerError> {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| ControllerError::Canonical(e.to_string()))?
            .as_millis(),
    )
    .map_err(|_| ControllerError::Mismatch)
}

pub(super) fn dispatch_deadline(
    started_ms: i64,
    max_wall_ms: i64,
    appointment_deadline: Option<i64>,
) -> Result<i64, ControllerError> {
    let local = started_ms
        .checked_add(max_wall_ms)
        .ok_or(ControllerError::Mismatch)?;
    let deadline = appointment_deadline.map_or(local, |appointed| local.min(appointed));
    if started_ms >= deadline {
        return Err(ControllerError::Mismatch);
    }
    Ok(deadline)
}

pub(super) fn admit_before_deadline(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    policy: wave::WavePolicy,
    now_ms: i64,
    deadline_ms: i64,
    cancel: &AtomicBool,
) -> Result<wave::Admission, ControllerError> {
    if clock()? >= deadline_ms || cancel.load(Ordering::SeqCst) {
        return Err(ControllerError::Mismatch);
    }
    let admission = crate::local_capture_notice::admit_for_owner(store, owner, policy, now_ms)?;
    // A concurrent writer can delay admission beyond the frozen expiry.
    // Its durable wave is preserved, but no execution journal or effect follows.
    if clock()? >= deadline_ms || cancel.load(Ordering::SeqCst) {
        return Err(ControllerError::Mismatch);
    }
    Ok(admission)
}

pub(super) fn check(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    spec: &RunSpec,
    cancel: &AtomicBool,
) -> Result<(), ControllerError> {
    let _authority = target::authorize(store, owner)?;
    let current = target::status(store, owner.target())?;
    let active = wave::load(
        store,
        &RecordId::parse(&spec.wave).map_err(|_| ControllerError::Mismatch)?,
    )?;
    if spec.target != owner.target()
        || active.spec.target != owner.target()
        || active.spec.revision != spec.revision
        || cancel.load(Ordering::SeqCst)
        || clock()? >= spec.deadline_ms
        || current.revision.as_ref().map(RecordId::as_str) != Some(spec.revision.as_str())
        || spec.epoch != owner.authority_epoch().as_str()
        || !matches!(
            current.phase,
            Phase::WaveFrozen | Phase::Composing | Phase::Verifying | Phase::WaitingForInput
        )
    {
        return Err(ControllerError::Mismatch);
    }
    Ok(())
}
