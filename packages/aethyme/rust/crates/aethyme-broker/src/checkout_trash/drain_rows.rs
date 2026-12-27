//! Which rows a drain deletes and records.

use super::*;

/// In-use entry names one run reports and the next run leaves out of the
/// backlog decision, at most.
pub(crate) const TRASH_IN_USE_NAMES_MAX: usize = 256;

/// The longest one deleter run's open-file observation may take.
pub(super) const DELETER_PROCESS_USE_BUDGET: Duration = Duration::from_secs(10);

/// Recorded entries the deleter still has to delete or confirm: every row
/// but those kept with a changed identity (confirmed ones, and pending ones
/// whose creator is gone and whose entry is on another device).
pub(crate) fn rows_awaiting_deletion(rows: &TrashRows) -> usize {
    rows.values()
        .flat_map(BTreeMap::values)
        .filter(|row| row.identity_mismatch.is_none())
        .count()
}

/// Apply what one drain did to the stored rows `current`: the drain read
/// `before` and left `after`. An entry it removed or forgot is dropped; for
/// an entry it kept, only the fields it changed (failures, pending, identity
/// mismatch) are
/// written, so a confirmation or a new row another process stored during
/// the drain survives.
pub(crate) fn apply_drain_rows(current: &mut TrashRows, before: &TrashRows, after: &TrashRows) {
    for (dir, entries) in before {
        for (name, was) in entries {
            match after.get(dir).and_then(|after| after.get(name)) {
                // A remount rebind: written only onto a stored row that is
                // still exactly the one the drain read and proved (nothing
                // else changed with it).
                Some(now) if now.device != was.device => {
                    if let Some(stored) = current.get_mut(dir) {
                        apply_rebind(stored, name, was, now.device);
                    }
                }
                Some(now) => {
                    if let Some(stored) =
                        current.get_mut(dir).and_then(|stored| stored.get_mut(name))
                    {
                        if now.failures != was.failures {
                            stored.failures = now.failures;
                        }
                        if now.pending != was.pending {
                            stored.pending = now.pending;
                        }
                        if now.identity_mismatch != was.identity_mismatch {
                            stored.identity_mismatch = now.identity_mismatch;
                        }
                    }
                }
                None => {
                    if let Some(stored) = current.get_mut(dir) {
                        stored.remove(name);
                    }
                }
            }
        }
    }
    current.retain(|_, entries| !entries.is_empty());
}

/// The order one trash directory's confirmed, broker-named entries are
/// deleted in: fewest failures first (capped at
/// [`TRASH_FAILURE_REPORT_AFTER`]), then oldest first by name. An entry
/// that failed is retried after the others, so it never holds them up.
pub(super) fn drain_order(entries: &BTreeMap<String, TrashRow>) -> Vec<String> {
    let mut order = entries
        .iter()
        .filter(|(name, row)| {
            is_broker_entry_name(name) && !row.pending && row.identity_mismatch.is_none()
        })
        .map(|(name, row)| (row.failures.min(TRASH_FAILURE_REPORT_AFTER), name.clone()))
        .collect::<Vec<_>>();
    order.sort();
    order.into_iter().map(|(_, name)| name).collect()
}
