//! Loading and verifying a lease, ids and time.

use super::*;

pub(super) fn verify_ownership(
    conn: &Connection,
    lease_id: &str,
    generation: u64,
    token: &str,
    active: bool,
) -> Result<(), HostResourceError> {
    let found: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT generation,ownership_token,state FROM resource_leases WHERE lease_id=?1",
            [lease_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((actual, stored, state)) = found else {
        return Err(HostResourceError::LeaseNotFound(lease_id.into()));
    };
    if actual as u64 != generation || stored != token {
        return Err(HostResourceError::OwnershipMismatch(lease_id.into()));
    }
    if active && state != "active" {
        return Err(HostResourceError::RequestNotActive {
            request_id: lease_id.into(),
            state,
        });
    }
    Ok(())
}

pub(super) fn load_lease(
    conn: &Connection,
    selector: &str,
    value: &str,
) -> Result<Option<HostResourceLease>, HostResourceError> {
    let predicate = match selector {
        "lease_id" => "lease_id=?1",
        "request_id" => "request_id=?1",
        _ => return Err(HostResourceError::InvalidRequest("invalid selector".into())),
    };
    let sql = format!(
        "SELECT lease_id,request_id,repository,worktree_fingerprint,run_id,generation,state,holder_pid,created_at,expires_at,released_at FROM resource_leases WHERE {predicate}"
    );
    let row = conn
        .query_row(&sql, [value], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, Option<i64>>(10)?,
            ))
        })
        .optional()?;
    let Some((
        lease_id,
        request_id,
        repository,
        worktree_fingerprint,
        run_id,
        generation,
        state,
        holder_pid,
        created_at,
        expires_at,
        released_at,
    )) = row
    else {
        return Ok(None);
    };
    let mut stmt=conn.prepare("SELECT resource_key,kind,value,units,capacity_limit FROM resource_allocations WHERE lease_id=?1 ORDER BY resource_key")?;
    let allocations = stmt
        .query_map([&lease_id], |r| {
            Ok(HostResourceAllocation {
                key: r.get(0)?,
                kind: r.get(1)?,
                value: r.get(2)?,
                units: r.get::<_, Option<i64>>(3)?.map(|v| v as u32),
                capacity_limit: r.get::<_, Option<i64>>(4)?.map(|v| v as u32),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(HostResourceLease {
        lease_id,
        request_id,
        repository,
        worktree_fingerprint,
        run_id,
        generation: generation as u64,
        state: HostLeaseState::parse(&state)?,
        holder_pid: holder_pid.map(|v| v as u32),
        created_at,
        expires_at,
        released_at,
        allocations,
    }))
}

pub(super) fn random_hex(conn: &Connection, bytes: usize) -> Result<String, HostResourceError> {
    Ok(
        conn.query_row("SELECT lower(hex(randomblob(?1)))", [bytes as i64], |r| {
            r.get(0)
        })?,
    )
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
