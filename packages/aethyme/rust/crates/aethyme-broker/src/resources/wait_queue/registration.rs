//! Registering, skipping and deleting a waiter.

use super::*;

/// Insert this request's waiter row, or refresh its heartbeat. Returns
/// whether it wrote.
#[allow(
    clippy::too_many_arguments,
    reason = "the row binds request identity, demand sets and registration explicitly"
)]
pub(in super::super) fn register_waiter(
    conn: &Connection,
    request: &HostResourceRequest,
    digest: &str,
    demands: &[WaiterDemand],
    reserved: &[WaiterDemand],
    registration: &WaitRegistration,
    own: Option<&QueuedWaiter>,
    now: i64,
) -> Result<bool, HostResourceError> {
    let to_json = |value: &[WaiterDemand]| {
        serde_json::to_string(value)
            .map_err(|error| HostResourceError::InvalidRequest(error.to_string()))
    };
    match own {
        Some(own) => {
            if !registration_needs_write(Some(own), reserved, registration, now) {
                return Ok(false);
            }
            conn.execute(
                "UPDATE resource_waiters SET heartbeat_at=?2,waiter_pid=?3,deadline_at=?4,\
                 reserved=?5 WHERE ticket=?1",
                params![
                    own.ticket,
                    now,
                    registration.pid,
                    registration.deadline_at,
                    to_json(reserved)?
                ],
            )?;
            Ok(true)
        }
        None => {
            // A re-entering waiter keeps its original ticket. AUTOINCREMENT
            // never hands a deleted ticket to anyone else, so it is free.
            conn.execute(
                "INSERT INTO resource_waiters \
                 (ticket,request_id,request_digest,repository,run_id,waiter_pid,demands,\
                  reserved,enqueued_at,deadline_at,heartbeat_at,times_skipped) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,0)",
                params![
                    registration.ticket,
                    request.request_id,
                    digest,
                    request.repository,
                    request.run_id,
                    registration.pid,
                    to_json(demands)?,
                    to_json(reserved)?,
                    registration.enqueued_at.unwrap_or(now).min(now),
                    registration.deadline_at,
                    now
                ],
            )?;
            Ok(true)
        }
    }
}

/// Count one skip on every earlier waiter this grant passed, and remember the
/// lease that did.
pub(in super::super) fn record_skips(
    conn: &Connection,
    ahead: &[&QueuedWaiter],
    demands: &[WaiterDemand],
    lease_id: &str,
) -> Result<(), HostResourceError> {
    for waiter in ahead.iter().filter(|waiter| waiter.shares_any(demands)) {
        conn.execute(
            "UPDATE resource_waiters SET times_skipped=times_skipped+1 WHERE ticket=?1",
            [waiter.ticket],
        )?;
        passing::record_pass(conn, waiter.ticket, lease_id)?;
    }
    Ok(())
}

pub(in super::super) fn delete_waiter(
    conn: &Connection,
    request_id: &str,
    pid: Option<i64>,
) -> Result<usize, HostResourceError> {
    if !waiters_table_exists(conn)? {
        return Ok(0);
    }
    Ok(match pid {
        Some(pid) => conn.execute(
            "DELETE FROM resource_waiters WHERE request_id=?1 AND waiter_pid=?2",
            params![request_id, pid],
        )?,
        None => conn.execute(
            "DELETE FROM resource_waiters WHERE request_id=?1",
            [request_id],
        )?,
    })
}
