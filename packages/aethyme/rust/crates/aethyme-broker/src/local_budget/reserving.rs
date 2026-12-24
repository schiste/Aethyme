//! Reserving budget once per nonce.

use super::*;

pub(super) fn insert(
    conn: &Connection,
    r: &Record,
    spec: &ReservationSpec,
    root: &RecordId,
) -> Result<(), BudgetError> {
    conn.execute("INSERT INTO local_budget_reservations(reservation,nonce,target,revision,wave,root,parent,body,phase,spent) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'reserved',?9)",params![r.id().as_str(),spec.request.nonce,spec.target,spec.revision,spec.wave,root.as_str(),spec.parent,r.canonical_bytes(),serde_json::to_vec(&Units::default())?])?;
    Ok(())
}

pub(super) fn nonce_key(conn: &Connection, nonce: &str) -> Result<Option<RecordId>, BudgetError> {
    let key: Option<String> = conn
        .query_row(
            "SELECT reservation FROM local_budget_reservations WHERE nonce=?1",
            [nonce],
            |r| r.get(0),
        )
        .optional()?;
    key.as_deref().map(id).transpose()
}

pub(super) fn duplicate(
    conn: &Connection,
    nonce: &str,
    r: &Record,
) -> Result<Option<Reservation>, BudgetError> {
    let key: Option<String> = conn
        .query_row(
            "SELECT reservation FROM local_budget_reservations WHERE nonce=?1",
            [nonce],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(key) = key {
        if key != r.id().as_str() {
            return Err(BudgetError::Immutable);
        }
        return Ok(Some(load_conn(conn, &id(&key)?)?));
    }
    Ok(None)
}

/// Reserve declared aggregate and objective envelopes in one transaction.
/// Optional analysis cannot use the protected mandatory/recovery headroom.
pub fn reserve(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    wave_id: &RecordId,
    request: Request,
    now_ms: i64,
) -> Result<Reservation, BudgetError> {
    reject_generic_resolution(request.kind)?;
    let _authority = target::authorize(store, owner)?;
    target::authorize(store, owner)?;
    if let Some(key) = nonce_key(store.read_connection(), &request.nonce)? {
        let existing = owned(store, owner, &key)?;
        if existing.spec.wave != wave_id.as_str()
            || existing.spec.parent.is_some()
            || existing.spec.request != request
        {
            return Err(BudgetError::Immutable);
        }
        return Ok(existing);
    }
    request.validate()?;
    if now_ms < 0
        || now_ms >= request.deadline_ms
        || request.deadline_ms.saturating_sub(now_ms) > 86_400_000
    {
        return Err(BudgetError::Invalid("deadline".into()));
    }
    let (w, state) = current(store, owner, wave_id, request.kind)?;
    let (p, policy) = project(store.read_connection(), owner.issuer())?;
    let (o, cap) = objective(
        store.read_connection(),
        owner.issuer(),
        &w.spec.objective_authorization,
        &p,
    )?;
    let spec = ReservationSpec {
        issuer: owner.issuer().into(),
        target: owner.target().into(),
        revision: w.spec.revision,
        wave: wave_id.to_string(),
        objective: w.spec.objective_authorization,
        project_policy: p.to_string(),
        objective_policy: o.to_string(),
        request,
        parent: None,
    };
    let r = record(&spec)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    guard(&tx, owner, &spec.revision, state.version)?;
    reject_overrun(&tx)?;
    if let Some(existing) = duplicate(&tx, &spec.request.nonce, &r)? {
        return Ok(existing);
    }
    let roots = rows(
        &tx,
        "SELECT reservation FROM local_budget_reservations WHERE parent IS NULL",
        &[],
    )?;
    if roots.len() >= policy.max_root_reservations {
        return Err(BudgetError::Capacity("ledger bound"));
    }
    let total = sum(roots.iter().map(charge))?.add(spec.request.units)?;
    if !total.within(policy.cap) {
        return Err(BudgetError::Capacity("project"));
    }
    let objective = sum(roots
        .iter()
        .filter(|r| r.spec.objective == spec.objective)
        .map(charge))?
    .add(spec.request.units)?;
    if !objective.within(cap) {
        return Err(BudgetError::Capacity("objective"));
    }
    if !spec.request.kind.recovery() {
        let used = sum(roots
            .iter()
            .filter(|r| !r.spec.request.kind.recovery())
            .map(charge))?
        .add(spec.request.units)?;
        if !used.within(policy.cap.subtract(policy.recovery_headroom)?) {
            return Err(BudgetError::Capacity("recovery headroom"));
        }
    }
    if spec.request.kind.optional() {
        let used = sum(roots
            .iter()
            .filter(|r| r.spec.request.kind.optional())
            .map(charge))?
        .add(spec.request.units)?;
        if !used.within(
            policy
                .cap
                .subtract(policy.recovery_headroom)?
                .subtract(policy.mandatory_headroom)?,
        ) {
            return Err(BudgetError::Capacity("mandatory headroom"));
        }
    }
    insert(&tx, &r, &spec, &r.id())?;
    tx.commit()?;
    load(store, &r.id())
}
