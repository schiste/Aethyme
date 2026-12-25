//! The in-flight submits as `status` shows them.

use super::*;

/// Every submit record in this repository, oldest first, with liveness,
/// stall and queue position derived at `now_ms`.
pub fn in_flight_submits(main_root: &Path, now_ms: i64) -> Vec<InFlightSubmit> {
    in_flight_with(main_root, now_ms, crate::broker::pid_alive)
}

/// Routine status reads only the records of its live-session inventory.
/// Historical files remain available to the full observer and queue-position
/// code; this projection never deletes records or authorizes process cleanup.
pub(crate) fn in_flight_for_sessions(
    main_root: &Path,
    now_ms: i64,
    sessions: impl IntoIterator<Item = i64>,
) -> Vec<InFlightSubmit> {
    let sessions = sessions
        .into_iter()
        .filter(|id| *id > 0)
        .collect::<std::collections::BTreeSet<_>>();
    let records = scoped_records(&sessions, |id| {
        use std::io::Read as _;
        let path = submits_dir(main_root).join(format!("session-{id}.json"));
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = options.open(path).ok()?;
        let metadata = file.metadata().ok()?;
        const LIMIT: u64 = 64 * 1024;
        if !metadata.is_file() || metadata.len() > LIMIT {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > LIMIT {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    });
    in_flight_records(records, now_ms, crate::broker::pid_alive)
}

pub(super) fn scoped_records(
    sessions: &std::collections::BTreeSet<i64>,
    mut read: impl FnMut(i64) -> Option<SubmitProgressRecord>,
) -> Vec<SubmitProgressRecord> {
    sessions
        .iter()
        .filter_map(|id| read(*id).filter(|record| record.session_id == *id))
        .collect()
}

pub(super) fn in_flight_with(
    main_root: &Path,
    now_ms: i64,
    alive: impl Fn(i64) -> bool,
) -> Vec<InFlightSubmit> {
    in_flight_records(read_records(main_root), now_ms, alive)
}
