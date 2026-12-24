//! Reconciling and closing.

use super::*;

/// Only explicit reconciled usage can turn unknown consumption into a receipt.
pub fn reconcile(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    key: &RecordId,
    version: i64,
    usage: Units,
    receipt: &RecordId,
) -> Result<Reservation, BudgetError> {
    let _authority = target::authorize(store, owner)?;
    charge_usage(store, owner, key, version, usage, receipt, true)
}

/// Release unused remainder only after all delegated/in-flight work settled.
/// Consumed descendants are rolled into the root charge exactly once.
pub fn close(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    key: &RecordId,
    version: i64,
) -> Result<Reservation, BudgetError> {
    let _authority = target::authorize(store, owner)?;
    let reservation = owned(store, owner, key)?;
    reject_generic_resolution(reservation.spec.request.kind)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let r = load_conn(&tx, key)?;
    if r.version != version {
        return Err(BudgetError::Stale);
    }
    if !matches!(r.state, State::Reserved | State::PartlyConsumed) {
        return Err(BudgetError::Pending);
    }
    let children = children(&tx, key)?;
    if children.iter().any(|c| c.state.held()) {
        return Err(BudgetError::Pending);
    }
    let spent = r.spent.add(sum(children.iter().map(charge))?)?;
    if !spent.within(r.allocated) {
        return Err(BudgetError::Invalid("delegated spending".into()));
    }
    let phase = if spent.zero() {
        State::ReleasedUnused
    } else {
        State::Consumed
    };
    tx.execute("UPDATE local_budget_reservations SET phase=?2,spent=?3,version=version+1 WHERE reservation=?1",params![key.as_str(),phase.code(),serde_json::to_vec(&spent)?])?;
    tx.commit()?;
    load(store, key)
}

/// Ledger totals count each root once. This report is not measured throughput.
pub fn charged(store: &CollaborationStore, owner: &ControllerOwner) -> Result<Units, BudgetError> {
    let _authority = target::authorize(store, owner)?;
    target::authorize(store, owner)?;
    project(store.read_connection(), owner.issuer())?;
    sum(rows(
        store.read_connection(),
        "SELECT reservation FROM local_budget_reservations WHERE parent IS NULL",
        &[],
    )?
    .iter()
    .map(charge))
}
