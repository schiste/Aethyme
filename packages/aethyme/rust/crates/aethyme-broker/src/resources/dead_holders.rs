//! Quarantining expired leases and dead holders.

use super::*;

pub(super) fn quarantine_expired(conn: &Connection, now: i64) -> Result<(), HostResourceError> {
    conn.execute("UPDATE resource_leases SET state='quarantined',updated_at=?1 WHERE state='active' AND expires_at<=?1",[now])?;
    Ok(())
}

/// Probe with signal 0: it reports whether a process can be signalled without
/// disturbing a live holder.
///
/// Deliberately conservative about PID reuse. A recycled PID reports *alive*,
/// which forgoes an early reclaim; the opposite bias would revoke a lease from a
/// running holder. Only a provably absent process (`ESRCH`) counts as gone, so a
/// PID this process may not signal (`EPERM`) is treated as alive.
pub(super) fn holder_process_is_gone(pid: i64) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    // SAFETY: `kill` with signal 0 checks existence and permission without
    // delivering a signal, taking the pid by value. It dereferences no pointer
    // this crate owns, so `pid` only has to be a valid i32.
    if unsafe { libc::kill(pid, 0) } == 0 {
        // An exited holder its parent never reaped still answers signal 0,
        // yet can never renew or release the lease: it is gone.
        return !crate::broker::pid_alive(i64::from(pid));
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// A holder that no longer exists can never renew or release its lease, so its
/// allocations pin the pool until the TTL elapses. On a pool whose limit a single
/// run consumes entirely, that stalls every gate on the machine -- across every
/// worktree and every session, not only the one that leaked (issue #139).
///
/// Reclaiming early is safe precisely because renewal comes from the holder
/// process: once it is gone nothing will renew, so quarantining only anticipates
/// an expiry that is already certain. Quarantine rather than release keeps the
/// existing reconciliation gate, so cleanup authority is still confirmed.
pub(super) fn quarantine_dead_holders(
    conn: &Connection,
    now: i64,
) -> Result<(), HostResourceError> {
    let candidates = {
        let mut stmt = conn.prepare(
            "SELECT lease_id,holder_pid FROM resource_leases \
             WHERE state='active' AND holder_pid IS NOT NULL",
        )?;
        stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?
    };
    for (lease_id, holder_pid) in candidates {
        if !holder_process_is_gone(holder_pid) {
            continue;
        }
        conn.execute(
            "UPDATE resource_leases SET state='quarantined',updated_at=?2 \
             WHERE lease_id=?1 AND state='active'",
            params![lease_id, now],
        )?;
    }
    Ok(())
}
