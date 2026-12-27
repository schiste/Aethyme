//! Live reservations ahead of this one.

use super::*;

/// Live reservations in `directory` made before `own` (all of them when
/// `own` is `None`), removing the ones whose holder is gone.
pub(super) fn live_slot_reservations_ahead(directory: &Path, own: Option<&str>) -> usize {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return 0;
    };
    let mut ahead = 0;
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || !name.ends_with(SLOT_RESERVATION_SUFFIX) {
            continue;
        }
        if own.is_some_and(|own| name.as_str() >= own) {
            continue;
        }
        let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(entry.path())
        else {
            continue;
        };
        match ExclusiveFileLock::try_acquire(file) {
            Ok(None) => ahead += 1,
            Ok(Some(_dead)) => {
                // Its holder is gone, or removed it itself just now. Counted
                // only when this reader removed it.
                if std::fs::remove_file(entry.path()).is_ok() {
                    crate::phase_telemetry::add("gate_slot_reservation_reaped", Duration::ZERO);
                }
            }
            Err(_) => {}
        }
    }
    ahead
}
