//! Using idle units past an earlier waiter that cannot use them yet.

use super::*;

/// Whether this demand may take idle units past every one of `earlier`: each
/// must still fit in the pool beside this demand and the running leases that
/// already passed it. Passers alone can then never keep a waiter out.
pub(super) fn may_pass(
    demand: &WaiterDemand,
    limit: u64,
    occupied: &[Occupied],
    earlier: &[&&QueuedWaiter],
) -> bool {
    let pool = demand.value.as_str();
    let requested = demand.units.unwrap_or(0);
    // Work outside the queue may stay, so a waiter needs room beside it too.
    let limit = limit.saturating_sub(unqueued_units(pool).into());
    let fits = |units: u64| units.saturating_add(requested) <= limit;
    fits(allocated_units(occupied, pool))
        && earlier.iter().all(|waiter| {
            let passed = occupied
                .iter()
                .filter(|o| o.kind == "capacity" && o.value == pool)
                .filter(|o| waiter.passed_by.contains(&o.lease_id))
                .filter_map(|o| o.units)
                .fold(0, |total: u64, units| total.saturating_add(units.into()));
            fits(waiter.units_on(pool).saturating_add(passed))
        })
        // Under pressure a pool admits less, so a waiter may need it empty.
        && host_memory_admission() == MemoryAdmission::Normal
}

/// The leases that passed each waiter, by ticket.
pub(super) fn load_passes(
    conn: &Connection,
) -> Result<BTreeMap<i64, BTreeSet<String>>, HostResourceError> {
    let mut passes = BTreeMap::<i64, BTreeSet<String>>::new();
    // Absent until a current binary opens the store for writing.
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='resource_queue_passes')",
        [],
        |row| row.get(0),
    )?;
    if exists {
        let mut stmt = conn.prepare("SELECT ticket,lease_id FROM resource_queue_passes")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            passes.entry(row.get(0)?).or_default().insert(row.get(1)?);
        }
    }
    Ok(passes)
}

/// Remember that `lease_id` was granted past the waiter with `ticket`, and
/// forget the leases that ended.
pub(super) fn record_pass(
    conn: &Connection,
    ticket: i64,
    lease_id: &str,
) -> Result<(), HostResourceError> {
    conn.execute(
        "DELETE FROM resource_queue_passes WHERE lease_id NOT IN \
         (SELECT lease_id FROM resource_leases WHERE state IN ('active','quarantined'))",
        [],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO resource_queue_passes (ticket,lease_id) VALUES (?1,?2)",
        params![ticket, lease_id],
    )?;
    Ok(())
}
