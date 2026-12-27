//! The waits recorded in a repository.

use super::*;

/// Every wait recorded in this repository, longest first.
pub fn current_waiters(main_root: &Path, now_ms: i64) -> Vec<CurrentWaiter> {
    current_with(main_root, now_ms, None, crate::broker::pid_alive)
}

pub(crate) fn current_session_waiters(
    main_root: &Path,
    now_ms: i64,
    session_id: i64,
) -> Vec<CurrentWaiter> {
    current_with(
        main_root,
        now_ms,
        Some(session_id),
        crate::broker::pid_alive,
    )
}

pub(super) fn current_with(
    main_root: &Path,
    now_ms: i64,
    session_id: Option<i64>,
    alive: impl Fn(i64) -> bool,
) -> Vec<CurrentWaiter> {
    let Ok(entries) = std::fs::read_dir(waits_dir(main_root)) else {
        return Vec::new();
    };
    let mut waiters = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<WaitRecord>(&bytes).ok())
        .filter(|record: &WaitRecord| session_id.is_none() || record.session_id == session_id)
        .map(|record| CurrentWaiter {
            alive: alive(record.pid),
            waited_ms: now_ms.saturating_sub(record.started_at_ms).max(0),
            pid: record.pid,
            session_id: record.session_id,
            kind: record.kind,
            resource: record.resource,
            holder: record.holder,
        })
        .collect::<Vec<_>>();
    waiters.sort_by(|a, b| {
        b.waited_ms
            .cmp(&a.waited_ms)
            .then_with(|| a.pid.cmp(&b.pid))
    });
    waiters
}
