//! Loading reservations.

use super::*;

pub(super) fn load_conn(conn: &Connection, key: &RecordId) -> Result<Reservation, BudgetError> {
    load_conn_at(conn, key, 0)
}

fn load_conn_at(
    conn: &Connection,
    key: &RecordId,
    depth: usize,
) -> Result<Reservation, BudgetError> {
    if depth >= MAX_LINEAGE_DEPTH {
        return Err(BudgetError::Invalid("lineage depth".into()));
    }
    type Row = (
        Vec<u8>,
        String,
        Vec<u8>,
        u32,
        i64,
        String,
        Option<String>,
        String,
        String,
        String,
        String,
    );
    let row:Row=conn.query_row("SELECT body,phase,spent,attempts,version,root,parent,target,revision,wave,nonce FROM local_budget_reservations WHERE reservation=?1",[key.as_str()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?,r.get(10)?))).optional()?.ok_or(BudgetError::Missing)?;
    let spec: ReservationSpec = decode(key.as_str(), &row.0)?;
    spec.request.validate()?;
    let spent: Units = serde_json::from_slice(&row.2)?;
    spent.validate()?;
    let state: State = serde_json::from_value(serde_json::Value::String(row.1))?;
    if spec.parent != row.6
        || spec.target != row.7
        || spec.revision != row.8
        || spec.wave != row.9
        || spec.request.nonce != row.10
        || !spent.within(spec.request.units)
        || row.3 > spec.request.max_attempts
        || row.4 < 0
    {
        return Err(BudgetError::Invalid("reservation index".into()));
    }
    let (p, _) = project(conn, &spec.issuer)?;
    let (o, cap) = objective(conn, &spec.issuer, &spec.objective, &p)?;
    if spec.project_policy != p.as_str()
        || spec.objective_policy != o.as_str()
        || !spec.request.units.within(cap)
    {
        return Err(BudgetError::Invalid("reservation policy".into()));
    }
    let root = id(&row.5)?;
    if spec.parent.is_none() && root != *key {
        return Err(BudgetError::Invalid("root lineage".into()));
    }
    if let Some(parent) = &spec.parent {
        let parent = load_conn_at(conn, &id(parent)?, depth + 1)?;
        if parent.root != root
            || parent.spec.issuer != spec.issuer
            || parent.spec.target != spec.target
            || parent.spec.revision != spec.revision
            || parent.spec.wave != spec.wave
            || parent.spec.objective != spec.objective
            || parent.spec.request.kind != spec.request.kind
            || parent.spec.request.recipe != spec.request.recipe
            || spec.request.deadline_ms > parent.spec.request.deadline_ms
            || spec.request.max_attempts > parent.spec.request.max_attempts
            || !spec.request.units.within(parent.allocated)
        {
            return Err(BudgetError::Invalid("delegation authority".into()));
        }
    }
    let (observed, receipt): (Option<Vec<u8>>, Option<String>) = conn.query_row(
        "SELECT observed_overrun,receipt FROM local_budget_reservations WHERE reservation=?1",
        [key.as_str()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let observed_overrun: Option<Units> = observed
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()?;
    if let Some(usage) = observed_overrun {
        usage.validate()?;
        if state != State::ConsumptionUnknown || receipt.is_none() {
            return Err(BudgetError::Invalid("overrun state".into()));
        }
    }
    Ok(Reservation {
        id: key.clone(),

        root,
        state,
        allocated: spec.request.units,
        spent,
        attempts: row.3,
        version: row.4,
        observed_overrun,
        receipt: receipt.as_deref().map(id).transpose()?,
        spec,
    })
}

pub fn load(store: &CollaborationStore, key: &RecordId) -> Result<Reservation, BudgetError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let r = load_conn(store.read_connection(), key)?;
    let w = wave::load(store, &id(&r.spec.wave)?)?;
    if r.spec.target != w.spec.target
        || r.spec.issuer != w.spec.issuer
        || r.spec.revision != w.spec.revision
        || r.spec.objective != w.spec.objective_authorization
    {
        return Err(BudgetError::Invalid("wave authorization".into()));
    }
    Ok(r)
}
