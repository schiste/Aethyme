//! Reclaiming dead capacity.

use super::*;

/// Reclaim only the allocation that becomes meaningless with the holder's
/// process: a capacity unit. Namespaces, ports, and exclusive keys remain on
/// the quarantined lease because they can correspond to residue on the host.
pub(super) fn reclaim_dead_capacity_with_diagnostics(
    conn: &Connection,
    now: i64,
) -> Result<HostResourceReapReportWithDiagnostics, HostResourceError> {
    let candidates = {
        let mut stmt = conn.prepare(
            "SELECT lease_id,generation,holder_pid FROM resource_leases \
             WHERE state='quarantined' AND holder_pid IS NOT NULL \
             AND NOT EXISTS (\
                 SELECT 1 FROM resource_reap_observations r \
                 WHERE r.lease_id=resource_leases.lease_id\
             ) \
             AND NOT EXISTS (\
                 SELECT 1 FROM resource_supervised_capacity_holds h \
                 WHERE h.lease_id=resource_leases.lease_id \
                   AND h.generation=resource_leases.generation\
             ) \
             ORDER BY generation",
        )?;
        stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)? as u64,
                row.get::<_, i64>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
    };
    let mut report = HostResourceReapReport {
        schema_version: HOST_RESOURCE_SCHEMA_VERSION,
        dead_holders_seen: 0,
        reclaimed_capacity_units: 0,
        released_leases: 0,
        retained_quarantined_leases: 0,
        leases: Vec::new(),
    };
    let mut not_reaped = Vec::new();
    for (lease_id, generation, holder_pid) in candidates {
        if !holder_process_is_gone(holder_pid) {
            not_reaped.push(HostResourceNotReapedLease {
                lease_id,
                reason: HostResourceNotReapedReason::NotProvenGone,
            });
            continue;
        }
        let observed = conn.execute(
            "INSERT INTO resource_reap_observations(lease_id,generation,reaped_at) \
             VALUES (?1,?2,?3) ON CONFLICT(lease_id) DO NOTHING",
            params![lease_id, generation as i64, now],
        )?;
        if observed == 0 {
            continue;
        }
        report.dead_holders_seen += 1;
        let capacity_units = conn.query_row(
            "SELECT COALESCE(SUM(units), 0) FROM resource_allocations \
             WHERE lease_id=?1 AND kind='capacity'",
            [&lease_id],
            |row| row.get::<_, i64>(0),
        )? as u32;
        if capacity_units > 0 {
            conn.execute(
                "DELETE FROM resource_allocations WHERE lease_id=?1 AND kind='capacity'",
                [&lease_id],
            )?;
        }
        let remaining_allocations: i64 = conn.query_row(
            "SELECT COUNT(*) FROM resource_allocations WHERE lease_id=?1",
            [&lease_id],
            |row| row.get(0),
        )?;
        let state = if remaining_allocations == 0 {
            conn.execute(
                "UPDATE resource_leases SET state='released',released_at=?2,updated_at=?2 \
                 WHERE lease_id=?1 AND state='quarantined'",
                params![lease_id, now],
            )?;
            report.released_leases += 1;
            HostLeaseState::Released
        } else {
            conn.execute(
                "UPDATE resource_leases SET updated_at=?2 WHERE lease_id=?1 AND state='quarantined'",
                params![lease_id, now],
            )?;
            report.retained_quarantined_leases += 1;
            HostLeaseState::Quarantined
        };
        report.reclaimed_capacity_units = report
            .reclaimed_capacity_units
            .saturating_add(capacity_units);
        report.leases.push(HostResourceReapLease {
            lease_id,
            generation,
            holder_pid: holder_pid as u32,
            capacity_units,
            state,
        });
    }
    Ok(HostResourceReapReportWithDiagnostics { report, not_reaped })
}
