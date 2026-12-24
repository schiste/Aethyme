//! Admitting and guarding execution.

use super::*;

/// Begin the owner-bound managed Local resolution route. Stable-key retries
/// report retained status only; they never return a dispatch capability.
pub fn begin_managed_resolution(
    store: &mut CollaborationStore,
    repo: &std::path::Path,
    owner: &ControllerOwner,
    command: &ManagedResolutionCommand,
) -> Result<ManagedResolutionOutcome, BudgetError> {
    managed_resolution::begin(store, repo, owner, command)
}

/// Admit one issuer-owned request through the selected budget lineage and
/// begin an allowed attempt. Both routes use the same request nonce; choosing a
/// second route for an existing nonce cannot create another root or child.
///
/// The clock is sampled once immediately before reservation and again after
/// that durable write, immediately before beginning the attempt. A first-clock
/// failure or reserve/delegate error before commit creates no new reservation.
/// A commit or post-commit read-back error can leave the outcome ambiguous;
/// reconcile using the same nonce before retrying, and never mint another nonce
/// to bypass that uncertainty. Once reserve or delegate returns successfully,
/// a later clock or attempt failure does not roll back that durable reservation
/// or retry it here. An idempotently returned reservation may begin another
/// attempt when the existing retry rules allow it.
/// The clock error is preserved, while budget errors are converted into the
/// caller's error type.
pub fn admit<E, F>(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    wave_id: &RecordId,
    request: Request,
    route: AdmissionRoute,
    mut now_ms: F,
) -> Result<Attempt, E>
where
    E: From<BudgetError>,
    F: FnMut() -> Result<i64, E>,
{
    let reservation = match route {
        AdmissionRoute::Direct => reserve(store, owner, wave_id, request, now_ms()?)?,
        AdmissionRoute::Delegated { parent } => {
            let existing_parent = owned(store, owner, &parent)?;
            if existing_parent.spec.wave != wave_id.as_str() {
                return Err(BudgetError::Immutable.into());
            }
            delegate(store, owner, &parent, request, now_ms()?)?
        }
    };
    let attempt_now = now_ms()?;
    begin_attempt(store, owner, &reservation.id, attempt_now).map_err(E::from)
}

/// Native execution adapter: a live pending attempt must name this exact frozen
/// execution recipe, current wave/revision/epoch and sufficient finite envelope.
/// Reading a reservation or importing an attempt's JSON cannot mint this permit.
pub(crate) fn authorize_execution(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    attempt: &Attempt,
    execution: &crate::execution_snapshot::ExecutionSnapshot,
    envelope: Units,
) -> Result<(), BudgetError> {
    let _authority = target::authorize(store, owner)?;
    reject_overrun(store.read_connection())?;
    let reservation = owned(store, owner, &attempt.reservation)?;
    let (wave, state) = current(
        store,
        owner,
        &id(&reservation.spec.wave)?,
        WorkKind::Verification,
    )?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| BudgetError::Stale)?
        .as_millis();
    envelope.validate()?;
    if attempt.project_dir != store.project_dir()
        || &attempt.epoch != owner.authority_epoch()
        || reservation.state != State::CompletionPending
        || reservation.version != attempt.version
        || reservation.attempts != attempt.number
        || reservation.spec.request.kind != WorkKind::Verification
        || reservation.spec.request.recipe != execution.id().as_str()
        || reservation.spec.revision != execution.target_revision().as_str()
        || wave.candidate_snapshot.as_ref().map(|id| id.as_str())
            != Some(execution.spec().candidate_source.as_str())
        || state.phase != Phase::Verifying
        || now >= reservation.spec.request.deadline_ms as u128
        || !envelope.within(attempt.remaining)
    {
        return Err(BudgetError::Stale);
    }
    Ok(())
}

pub(crate) struct ExecutionGuard<'a> {
    pub(super) _authority: crate::local_authority::Guard,
    pub(super) _transaction: rusqlite::Transaction<'a>,
}

pub(crate) fn execution_guard<'a>(
    store: &'a CollaborationStore,
    owner: &ControllerOwner,
    attempt: &Attempt,
    execution: &crate::execution_snapshot::ExecutionSnapshot,
    envelope: Units,
) -> Result<ExecutionGuard<'a>, BudgetError> {
    let authority = target::authorize(store, owner)?;
    // Settlement, stop and producer changes cannot race the dispatch decision
    // between its final ledger read and daemon start acknowledgement.
    let transaction = rusqlite::Transaction::new_unchecked(
        store.read_connection(),
        TransactionBehavior::Immediate,
    )?;
    authorize_execution(store, owner, attempt, execution, envelope)?;
    Ok(ExecutionGuard {
        _authority: authority,
        _transaction: transaction,
    })
}
