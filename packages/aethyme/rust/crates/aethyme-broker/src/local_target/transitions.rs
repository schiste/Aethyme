//! Which phase may follow which, and moving between them.

use super::*;

impl Phase {
    /// State-model relation only, not authorization or a verification receipt.
    pub fn allows(self, next: Self) -> bool {
        use Phase::*;
        matches!(
            (self, next),
            (Disabled, Idle)
                | (Idle, Admitting)
                | (Admitting, WaveFrozen)
                | (WaveFrozen, Composing)
                | (Composing, Verifying)
                | (Verifying, ReadyForAcceptance)
                | (ReadyForAcceptance, AwaitingProviderOrReview)
                | (AwaitingProviderOrReview, Accepted)
                | (Accepted, PublicationConfirmed)
                | (PublicationConfirmed, Idle)
                | (StopRequested, Stopped)
        ) || (self.working()
            && (next.waiting()
                || matches!(
                    next,
                    BlockedRequirement | BlockedTargetDrift | StopRequested | OutcomeUnknown
                )))
            || ((self.waiting()
                || matches!(
                    self,
                    Idle | BlockedRequirement | BlockedTargetDrift | OutcomeUnknown
                ))
                && next == StopRequested)
    }
}

/// Compare-and-swap transitions reject delayed listener work. Acceptance
/// transitions require a future trusted adapter and are refused here.
pub fn transition(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    expected_version: i64,
    next: Phase,
) -> Result<ControllerStatus, TargetError> {
    let _authority = authorize(store, owner)?;
    let observed = status(store, &owner.target)?;
    if observed.version != expected_version {
        return Err(TargetError::StaleVersion);
    }
    if !observed.phase.allows(next) {
        return Err(TargetError::Transition {
            from: observed.phase,
            to: next,
        });
    }
    if matches!(
        next,
        Phase::ReadyForAcceptance
            | Phase::AwaitingProviderOrReview
            | Phase::Accepted
            | Phase::PublicationConfirmed
    ) {
        return Err(TargetError::VerificationUnavailable);
    }
    if observed.revision.is_none() {
        return Err(TargetError::Missing);
    }
    let resume = next.waiting().then(|| observed.phase.code());
    let changed = store.connection().execute(
        "UPDATE local_targets SET phase = ?3, resume_phase = ?4, version = version + 1 WHERE target = ?1 AND version = ?2",
        params![owner.target, expected_version, next.code(), resume],
    )?;
    if changed != 1 {
        return Err(TargetError::StaleVersion);
    }
    status(store, &owner.target)
}

/// Resume only the exact phase that was held, never skip verification.
pub fn resume(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    expected_version: i64,
) -> Result<ControllerStatus, TargetError> {
    let _authority = authorize(store, owner)?;
    let observed = status(store, &owner.target)?;
    if observed.version != expected_version {
        return Err(TargetError::StaleVersion);
    }
    let previous = observed
        .resume_phase
        .filter(|p| p.working())
        .ok_or(TargetError::Frozen)?;
    if !observed.phase.waiting() {
        return Err(TargetError::Frozen);
    }
    let changed = store.connection().execute(
        "UPDATE local_targets SET phase = ?3, resume_phase = NULL, version = version + 1 WHERE target = ?1 AND version = ?2",
        params![owner.target, expected_version, previous.code()],
    )?;
    if changed != 1 {
        return Err(TargetError::StaleVersion);
    }
    status(store, &owner.target)
}
