//! Loading and reaping the waiters table.

use super::*;

pub(in super::super) fn waiters_table_exists(conn: &Connection) -> Result<bool, HostResourceError> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='resource_waiters')",
        [],
        |row| row.get(0),
    )?)
}

/// Every waiter row in arrival order. An absent table (a store no current
/// binary has opened for writing yet) is an empty queue.
pub(in super::super) fn load_waiters(
    conn: &Connection,
) -> Result<Vec<QueuedWaiter>, HostResourceError> {
    if !waiters_table_exists(conn)? {
        return Ok(Vec::new());
    }
    let mut passes = passing::load_passes(conn)?;
    let mut stmt = conn.prepare(
        "SELECT ticket,request_id,request_digest,repository,run_id,waiter_pid,demands,\
         enqueued_at,deadline_at,heartbeat_at,times_skipped,reserved \
         FROM resource_waiters ORDER BY ticket",
    )?;
    let rows = stmt
        .query_map([], |row| {
            let demands: String = row.get(6)?;
            let reserved: String = row.get(11)?;
            let ticket = row.get(0)?;
            Ok(QueuedWaiter {
                ticket,
                passed_by: passes.remove(&ticket).unwrap_or_default(),
                request_id: row.get(1)?,
                request_digest: row.get(2)?,
                repository: row.get(3)?,
                run_id: row.get(4)?,
                waiter_pid: row.get(5)?,
                demands: serde_json::from_str(&demands).ok(),
                enqueued_at: row.get(7)?,
                deadline_at: row.get(8)?,
                heartbeat_at: row.get(9)?,
                times_skipped: u64::try_from(row.get::<_, i64>(10)?).unwrap_or(0),
                reserved: serde_json::from_str(&reserved).ok(),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Live waiters only, without writing. Read-only callers use this.
pub(in super::super) fn live_waiters(
    conn: &Connection,
    now: i64,
) -> Result<Vec<QueuedWaiter>, HostResourceError> {
    Ok(load_waiters(conn)?
        .into_iter()
        .filter(|waiter| !waiter.is_dead(now))
        .collect())
}

/// Delete dead waiter rows and return the live ones. Dead rows never gate
/// anyone, so reaping is only housekeeping; no operator action is needed.
pub(in super::super) fn reap_dead_waiters(
    conn: &Connection,
    now: i64,
) -> Result<(Vec<QueuedWaiter>, u64), HostResourceError> {
    let mut live = Vec::new();
    let mut reaped = 0_u64;
    for waiter in load_waiters(conn)? {
        if waiter.is_dead(now) {
            reaped = reaped.saturating_add(conn.execute(
                "DELETE FROM resource_waiters WHERE ticket=?1 AND request_id=?2",
                params![waiter.ticket, waiter.request_id],
            )? as u64);
        } else {
            live.push(waiter);
        }
    }
    Ok((live, reaped))
}
