//! What current leases occupy.

use super::*;

pub(super) fn supervised_request_digest(
    request: &HostResourceRequest,
) -> Result<String, HostResourceError> {
    let generic_digest = request_digest(request)?;
    let mut digest = Sha256::new();
    digest.update(b"aethyme-host-resource-supervised/v1\0");
    digest.update(generic_digest.as_bytes());
    Ok(format!("{:x}", digest.finalize()))
}

pub(super) struct Occupied {
    pub(super) lease_id: String,
    pub(super) generation: i64,
    pub(super) kind: String,
    pub(super) value: String,
    pub(super) units: Option<u32>,
    pub(super) limit: Option<u32>,
    pub(super) holder_pid: Option<i64>,
    /// A named resource stays reserved after its holder dies, so the waiter needs
    /// to be told that waiting cannot resolve it.
    pub(super) holder_gone: bool,
    /// A supervised run keeps capacity reserved until observed group absence or
    /// generation-bound reconciliation, even after its coordinator PID dies.
    pub(super) supervised_hold: bool,
    /// Set when the lease is quarantined, whether or not its holder still runs.
    pub(super) quarantined: bool,
}

/// Quarantined leases keep occupying their resources, because reusing a name
/// whose cleanup was never confirmed is exactly what quarantine exists to
/// prevent. Capacity is the one exception, and only for a provably dead holder.
///
/// The two kinds reserve different things. A namespace or exclusive key names a
/// real artifact -- a database, a directory -- that may still hold residue, so it
/// stays reserved until reconciliation proves cleanup. A capacity unit is a pure
/// counter reserving machine throughput, with no artifact to leave dirty, so once
/// the process consuming that throughput is gone the unit reserves nothing at all.
/// Holding it merely stalls the pool (issue #139).
///
/// Liveness rather than state is the test on purpose: a quarantined holder that is
/// still running keeps its units, because it is still consuming the CPU and memory
/// the pool exists to bound.
pub(super) fn load_occupied(conn: &Connection) -> Result<Vec<Occupied>, HostResourceError> {
    let schema_version = store_schema_version(conn)?;
    let mut stmt = if schema_version >= HOST_RESOURCE_STORE_SCHEMA_VERSION {
        conn.prepare(
            "SELECT a.lease_id,l.generation,a.kind,a.value,a.units,a.capacity_limit,l.holder_pid,\
             EXISTS(SELECT 1 FROM resource_supervised_capacity_holds h \
                    WHERE h.lease_id=l.lease_id AND h.generation=l.generation),l.state \
             FROM resource_allocations a JOIN resource_leases l ON l.lease_id=a.lease_id \
             WHERE l.state IN ('active','quarantined') ORDER BY l.generation,a.resource_key",
        )?
    } else {
        conn.prepare(
            "SELECT a.lease_id,l.generation,a.kind,a.value,a.units,a.capacity_limit,l.holder_pid,0,l.state \
             FROM resource_allocations a JOIN resource_leases l ON l.lease_id=a.lease_id \
             WHERE l.state IN ('active','quarantined') ORDER BY l.generation,a.resource_key",
        )?
    };
    let rows = stmt
        .query_map([], |row| {
            let holder_pid = row.get::<_, Option<i64>>(6)?;
            Ok(Occupied {
                lease_id: row.get(0)?,
                generation: row.get(1)?,
                kind: row.get(2)?,
                value: row.get(3)?,
                units: row.get::<_, Option<i64>>(4)?.map(|v| v as u32),
                limit: row.get::<_, Option<i64>>(5)?.map(|v| v as u32),
                holder_pid,
                holder_gone: holder_pid.is_some_and(holder_process_is_gone),
                supervised_hold: row.get(7)?,
                quarantined: row.get::<_, String>(8)? == "quarantined",
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .filter(|occupied| {
            occupied.kind != "capacity"
                || occupied.supervised_hold
                || !occupied.holder_pid.is_some_and(holder_process_is_gone)
        })
        .collect())
}
