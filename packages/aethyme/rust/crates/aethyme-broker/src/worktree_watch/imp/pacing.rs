//! Coalescing events and writing the status file.

use super::*;

/// Keep taking events for [`COALESCE`] after the first one of a round.
/// A round therefore lasts at least that long while events keep coming,
/// however many are queued: the loop never spins.
pub(super) fn coalesce(events: &Events, core: &mut Core) -> io::Result<()> {
    let deadline = Instant::now() + COALESCE;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        match events.recv_timeout(remaining) {
            Ok((source, event)) => {
                Stats::bump(&core.stats.events_coalesced);
                core.record(source.as_deref(), event);
            }
            Err(RecvTimeoutError::Timeout) => return Ok(()),
            Err(RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("file watcher closed its channel"));
            }
        }
    }
}

pub(super) fn write_status(directory: &Path, core: &Core) {
    if let Ok(bytes) = serde_json::to_vec_pretty(&core.stats.to_json(&core.epoch)) {
        hint(write_atomically(&directory.join(STATUS), &bytes));
    }
}
