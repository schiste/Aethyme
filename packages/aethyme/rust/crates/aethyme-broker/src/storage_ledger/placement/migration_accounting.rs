//! Entering moved archives in the ledger.

use super::*;

/// Account for the archives moved this pass in the ledger, instead of
/// having the next pass walk both roots' recovery archives again: each is
/// dropped from host state's entry and measured (that archive alone) into
/// the storage root's. An entry the ledger cannot update this way (not yet
/// discovered or measured, or a walk in progress) is noted for measuring.
pub(crate) fn account_moved_archives(
    ledger: &mut Ledger,
    host_state: &Path,
    storage_root: &Path,
    moved: &[String],
    beat: &mut dyn FnMut(),
) {
    if moved.is_empty() {
        return;
    }
    let _span = crate::phase_telemetry::span("storage_placement_account_moved");
    fn archives_of(item: &Item, root: &Path) -> bool {
        item.root == root
            && item.name == RECOVERY_ARCHIVE_DIRECTORY
            && item.class == Class::RecoveryArchives
    }
    let host = ledger
        .items
        .iter_mut()
        .find(|item| archives_of(item, host_state));
    match host {
        Some(item) if item.measured && item.walk.is_none() => {
            item.children.retain(|child| !moved.contains(&child.name));
            super::super::set_child_totals(item);
            crate::phase_telemetry::add("storage_placement_ledger_updated", Duration::ZERO);
        }
        _ => {
            crate::phase_telemetry::add("storage_placement_ledger_noted", Duration::ZERO);
            super::super::note_written(host_state, RootKind::HostState, RECOVERY_ARCHIVE_DIRECTORY);
        }
    }
    let stored = ledger
        .items
        .iter_mut()
        .find(|item| archives_of(item, storage_root));
    match stored {
        Some(item) if item.measured && item.walk.is_none() => {
            for id in moved {
                item.children.retain(|child| child.name != *id);
                if let Some(child) = super::super::measure_child(item, id, beat) {
                    item.children.push(child);
                }
            }
            super::super::set_child_totals(item);
            crate::phase_telemetry::add("storage_placement_ledger_updated", Duration::ZERO);
        }
        _ => {
            crate::phase_telemetry::add("storage_placement_ledger_noted", Duration::ZERO);
            super::super::note_written(host_state, RootKind::Storage, RECOVERY_ARCHIVE_DIRECTORY);
        }
    }
}
