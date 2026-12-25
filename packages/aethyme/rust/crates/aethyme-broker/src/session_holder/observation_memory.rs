//! Whether this thread listed processes.

use super::*;

pub(super) fn note_process_table_observation(complete: bool) {
    LAST_PROCESS_TABLE_OBSERVATION.with(|last| {
        if last.get() != Some(true) {
            last.set(Some(complete));
        }
    });
}

/// Whether this thread listed processes since the last call (`Some(true)`),
/// was refused every time (`Some(false)`), or did not try (`None`); resets.
pub(crate) fn take_last_process_table_observation() -> Option<bool> {
    LAST_PROCESS_TABLE_OBSERVATION.with(std::cell::Cell::take)
}
