//! Charging usage and settling.

use super::*;

pub(crate) fn execution_unknown(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    attempt: &Attempt,
    detail: &str,
) -> Result<(), BudgetError> {
    mark_unknown(store, owner, &attempt.reservation, attempt.version, detail)?;
    Ok(())
}

pub(super) fn charge_usage(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    key: &RecordId,
    version: i64,
    usage: Units,
    receipt: &RecordId,
    reconcile: bool,
) -> Result<Reservation, BudgetError> {
    let reservation = owned(store, owner, key)?;
    reject_generic_resolution(reservation.spec.request.kind)?;
    usage.validate()?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let r = load_conn(&tx, key)?;
    let expected = if reconcile {
        State::ConsumptionUnknown
    } else {
        State::CompletionPending
    };
    if r.version != version || r.state != expected {
        return Err(BudgetError::Stale);
    }
    if children(&tx, key)?.iter().any(|c| c.state.held()) {
        return Err(BudgetError::Pending);
    }
    let assigned: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_budget_receipts WHERE receipt=?1)",
        [receipt.as_str()],
        |r| r.get(0),
    )?;
    if assigned {
        return Err(BudgetError::ReceiptReplay);
    }
    // A disputed overrun has no qualified correction workflow in this model.
    // Repeating observations cannot mint rows or erase the recorded lower bound.
    if r.observed_overrun.is_some() {
        return Err(BudgetError::UsageExceeded);
    }
    tx.execute(
        "INSERT INTO local_budget_receipts(receipt,reservation,attempt,usage) VALUES(?1,?2,?3,?4)",
        params![
            receipt.as_str(),
            key.as_str(),
            r.attempts,
            serde_json::to_vec(&usage)?
        ],
    )?;
    let next = r.spent.add(usage)?;

    let children_spent = sum(children(&tx, key)?.iter().map(charge))?;
    if !next.add(children_spent)?.within(r.allocated) {
        tx.execute("UPDATE local_budget_reservations SET phase='consumption_unknown',detail='usage exceeded reserved envelope',observed_overrun=?2,receipt=?3,version=version+1 WHERE reservation=?1",params![key.as_str(),serde_json::to_vec(&usage)?,receipt.as_str()])?;
        tx.commit()?;
        return Err(BudgetError::UsageExceeded);
    }
    tx.execute("UPDATE local_budget_reservations SET phase='partly_consumed',spent=?2,receipt=?3,detail=NULL,version=version+1 WHERE reservation=?1",params![key.as_str(),serde_json::to_vec(&next)?,receipt.as_str()])?;
    tx.commit()?;
    load(store, key)
}

/// Owner-supplied accounting only. A future trusted receipt adapter must verify
/// producer, exact attempt/profile and actual usage before calling this API.
pub fn settle(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    attempt: &Attempt,
    usage: Units,
    receipt: &RecordId,
) -> Result<Reservation, BudgetError> {
    let _authority = target::authorize(store, owner)?;
    if &attempt.epoch != owner.authority_epoch() {
        return Err(BudgetError::Stale);
    }
    charge_usage(
        store,
        owner,
        &attempt.reservation,
        attempt.version,
        usage,
        receipt,
        false,
    )
}

/// Conservative crash/provider ambiguity. No automatic timeout release.
pub fn mark_unknown(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    key: &RecordId,
    version: i64,
    detail: &str,
) -> Result<Reservation, BudgetError> {
    let _authority = target::authorize(store, owner)?;
    owned(store, owner, key)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let r = load_conn(&tx, key)?;
    if r.version != version || r.state != State::CompletionPending {
        return Err(BudgetError::Stale);
    }
    tx.execute("UPDATE local_budget_reservations SET phase='consumption_unknown',detail=?2,version=version+1 WHERE reservation=?1",params![key.as_str(),detail])?;
    tx.commit()?;
    load(store, key)
}
