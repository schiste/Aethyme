//! Finding leases that can be reclaimed.

use super::*;

/// Every write path quarantines stale holders and reclaims their unusable
/// capacity before reading occupancy, so a stalled pool frees itself at the
/// next attempt rather than requiring an operator to notice.
pub(super) fn quarantine_reclaimable(
    conn: &Connection,
    now: i64,
) -> Result<HostResourceReapReport, HostResourceError> {
    quarantine_reclaimable_with_diagnostics(conn, now).map(|report| report.report)
}

pub(super) fn quarantine_reclaimable_with_diagnostics(
    conn: &Connection,
    now: i64,
) -> Result<HostResourceReapReportWithDiagnostics, HostResourceError> {
    quarantine_expired(conn, now)?;
    quarantine_dead_holders(conn, now)?;
    reclaim_dead_capacity_with_diagnostics(conn, now)
}

pub(super) struct PendingReapCandidate {
    pub(in super::super) lease_id: String,
    pub(in super::super) generation: u64,
    pub(in super::super) holder_pid: i64,
    pub(in super::super) expires_at: i64,
    pub(in super::super) quarantined: bool,
    pub(in super::super) unresolved_preparation: bool,
}

/// Project active-to-quarantined transitions without writing. Use the same
/// settlement predicate as the insertion fence authorizing actual reclamation;
/// leave the existing reaper's legacy-registry behavior unchanged.
pub(super) fn pending_reap_candidates(
    conn: &Connection,
) -> Result<Vec<PendingReapCandidate>, HostResourceError> {
    let managed_version: i64 = conn.query_row(
        "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
        [],
        |row| row.get(0),
    )?;
    let unresolved = match managed_version {
        // Producer records cannot exist in these known schemas.
        1 | 2 => "0".to_owned(),
        // Schema 3 has producers but no immutable settlement proofs. Keep
        // every linked lease fenced, regardless of a legacy terminal label.
        3 => "EXISTS (SELECT 1 FROM managed_storage_preparation_producers p
              WHERE p.lease_id=resource_leases.lease_id
                AND p.generation=resource_leases.generation)"
            .to_owned(),
        4 => managed_storage_unresolved_producer_predicate_sql(
            "resource_leases.lease_id",
            "resource_leases.generation",
        ),
        _ => {
            return Err(HostResourceError::InvalidRequest(format!(
                "unsupported managed storage schema {managed_version}"
            )));
        }
    };
    let sql = format!(
        "SELECT lease_id,generation,holder_pid,expires_at,state='quarantined',({unresolved})
         FROM resource_leases
         WHERE state IN ('quarantined','active') AND holder_pid IS NOT NULL
           AND NOT EXISTS (
               SELECT 1 FROM resource_reap_observations r
               WHERE r.lease_id=resource_leases.lease_id
           )
           AND NOT EXISTS (
               SELECT 1 FROM resource_supervised_capacity_holds h
               WHERE h.lease_id=resource_leases.lease_id
                 AND h.generation=resource_leases.generation
           )
         ORDER BY generation"
    );
    let mut stmt = conn.prepare(&sql)?;
    Ok(stmt
        .query_map([], |row| {
            Ok(PendingReapCandidate {
                lease_id: row.get(0)?,
                generation: row.get::<_, i64>(1)? as u64,
                holder_pid: row.get(2)?,
                expires_at: row.get(3)?,
                quarantined: row.get(4)?,
                unresolved_preparation: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?)
}
