//! Delegating to children and beginning attempts.

use super::*;

pub(super) fn owned(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    key: &RecordId,
) -> Result<Reservation, BudgetError> {
    target::authorize(store, owner)?;
    let r = load(store, key)?;
    if r.spec.target != owner.target() || r.spec.issuer != owner.issuer() {
        return Err(BudgetError::Stale);
    }
    Ok(r)
}

pub(super) fn children(conn: &Connection, key: &RecordId) -> Result<Vec<Reservation>, BudgetError> {
    rows(
        conn,
        "SELECT reservation FROM local_budget_reservations WHERE parent=?1",
        &[key.as_str()],
    )
}

/// Delegation subdivides existing allowance; it never charges a new root cap.
pub fn delegate(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    parent: &RecordId,
    mut request: Request,
    now_ms: i64,
) -> Result<Reservation, BudgetError> {
    reject_generic_resolution(request.kind)?;
    let _authority = target::authorize(store, owner)?;
    let parent = owned(store, owner, parent)?;
    reject_generic_resolution(parent.spec.request.kind)?;
    if let Some(key) = nonce_key(store.read_connection(), &request.nonce)? {
        let existing = owned(store, owner, &key)?;
        if existing.spec.parent.as_deref() != Some(parent.id.as_str())
            || existing.spec.request != request
        {
            return Err(BudgetError::Immutable);
        }
        return Ok(existing);
    }
    request.validate()?;

    if !matches!(parent.state, State::Reserved | State::PartlyConsumed)
        || now_ms < 0
        || now_ms >= request.deadline_ms
        || request.deadline_ms > parent.spec.request.deadline_ms
        || request.kind != parent.spec.request.kind
        || request.recipe != parent.spec.request.recipe
        || request.max_attempts > parent.spec.request.max_attempts
    {
        return Err(BudgetError::Pending);
    }
    let (_, state) = current(store, owner, &id(&parent.spec.wave)?, request.kind)?;
    // Children inherit the pinned recipe/class and retry envelope; the issuer
    // cannot promote optional work by relabelling a delegated allocation.
    request.kind = parent.spec.request.kind;
    let spec = ReservationSpec {
        request,
        parent: Some(parent.id.to_string()),
        ..parent.spec.clone()
    };
    let record = record(&spec)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    guard(&tx, owner, &spec.revision, state.version)?;
    reject_overrun(&tx)?;
    let latest = load_conn(&tx, &parent.id)?;
    if latest.version != parent.version {
        return Err(BudgetError::Stale);
    }
    if let Some(existing) = duplicate(&tx, &spec.request.nonce, &record)? {
        return Ok(existing);
    }
    let mut ancestor = Some(parent.id.clone());
    let mut depth = 0;
    while let Some(key) = ancestor {
        depth += 1;
        if depth >= MAX_LINEAGE_DEPTH {
            return Err(BudgetError::Capacity("delegation depth"));
        }
        let r = load_conn(&tx, &key)?;
        if r.root != parent.root {
            return Err(BudgetError::Invalid("delegation lineage".into()));
        }
        ancestor = r.spec.parent.as_deref().map(id).transpose()?;
    }
    let records: i64 = tx.query_row(
        "SELECT count(*) FROM local_budget_reservations WHERE root=?1",
        [parent.root.as_str()],
        |r| r.get(0),
    )?;
    if records >= MAX_LINEAGE_RECORDS {
        return Err(BudgetError::Capacity("lineage records"));
    }
    let used = parent
        .spent
        .add(sum(children(&tx, &parent.id)?.iter().map(charge))?)?;
    if !used.add(spec.request.units)?.within(parent.allocated) {
        return Err(BudgetError::Capacity("parent"));
    }
    insert(&tx, &record, &spec, &parent.root)?;
    tx.execute(
        "UPDATE local_budget_reservations SET version=version+1 WHERE reservation=?1",
        [parent.id.as_str()],
    )?;
    tx.commit()?;
    load(store, &record.id())
}

/// Persist completion_pending before external dispatch. Deadline expiration
/// does not settle prior work, and retry counters never reset the spent units.
pub fn begin_attempt(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    key: &RecordId,
    now_ms: i64,
) -> Result<Attempt, BudgetError> {
    let _authority = target::authorize(store, owner)?;
    let r = owned(store, owner, key)?;
    reject_generic_resolution(r.spec.request.kind)?;
    let (_, state) = current(store, owner, &id(&r.spec.wave)?, r.spec.request.kind)?;
    if now_ms < 0 || now_ms >= r.spec.request.deadline_ms {
        return Err(BudgetError::Invalid("deadline".into()));
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    guard(&tx, owner, &r.spec.revision, state.version)?;
    reject_overrun(&tx)?;
    let r = load_conn(&tx, key)?;
    if !matches!(r.state, State::Reserved | State::PartlyConsumed)
        || children(&tx, key)?.iter().any(|c| c.state.held())
    {
        return Err(BudgetError::Pending);
    }
    if r.attempts >= r.spec.request.max_attempts {
        return Err(BudgetError::AttemptsExhausted);
    }
    // Every subdivided ancestor retains its own retry envelope. Grandchildren
    // share a smaller parent's allowance even when the root has more attempts.
    let mut ancestor = Some(r.id.clone());
    while let Some(key) = ancestor {
        let allocation = load_conn(&tx, &key)?;
        let used_attempts: u32 = tx.query_row(
            "WITH RECURSIVE subtree(reservation) AS (SELECT ?1 UNION ALL SELECT r.reservation FROM local_budget_reservations r JOIN subtree s ON r.parent=s.reservation) SELECT coalesce(sum(attempts),0) FROM local_budget_reservations WHERE reservation IN (SELECT reservation FROM subtree)",
            [key.as_str()], |row| row.get(0))?;
        if used_attempts >= allocation.spec.request.max_attempts {
            return Err(BudgetError::AttemptsExhausted);
        }
        ancestor = allocation.spec.parent.as_deref().map(id).transpose()?;
    }
    let used = r.spent.add(sum(children(&tx, key)?.iter().map(charge))?)?;
    let remaining = r.allocated.subtract(used)?;
    if remaining.zero() {
        return Err(BudgetError::Capacity("reservation"));
    }

    tx.execute("UPDATE local_budget_reservations SET phase='completion_pending',attempts=attempts+1,version=version+1 WHERE reservation=?1",[key.as_str()])?;
    tx.commit()?;
    Ok(Attempt {
        reservation: key.clone(),
        version: r.version + 1,
        number: r.attempts + 1,
        remaining,
        epoch: owner.authority_epoch().clone(),
        project_dir: store.project_dir().to_owned(),
    })
}
