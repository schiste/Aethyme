//! Reading the progress records on disk.

use super::*;

pub(super) fn submits_dir(main_root: &Path) -> PathBuf {
    main_root.join(".aethyme/run/submits")
}

pub(super) fn in_flight_records(
    records: Vec<SubmitProgressRecord>,
    now_ms: i64,
    alive: impl Fn(i64) -> bool,
) -> Vec<InFlightSubmit> {
    let mut records = records
        .into_iter()
        .map(|record| {
            let live = alive(record.pid);
            (record, live)
        })
        .collect::<Vec<_>>();
    records.sort_by_key(|(record, _)| (record.started_at_ms, record.session_id));
    let positions = slot_positions(&records, now_ms);
    let stall_after_ms = SUBMIT_STALL_AFTER.as_millis() as i64;
    records
        .iter()
        .map(|(record, live)| {
            let last_progress_age_ms = now_ms.saturating_sub(record.last_progress_at_ms);
            InFlightSubmit {
                session_id: record.session_id,
                pid: record.pid,
                phase: record.phase.clone(),
                elapsed_ms: now_ms.saturating_sub(record.started_at_ms),
                phase_elapsed_ms: now_ms.saturating_sub(record.phase_started_at_ms),
                last_progress: record.last_progress.clone(),
                last_progress_age_ms,
                alive: *live,
                possibly_stalled: !*live || last_progress_age_ms >= stall_after_ms,
                stall_after_ms,
                position: positions
                    .iter()
                    .find(|(session, _)| *session == record.session_id)
                    .map(|(_, position)| position.clone()),
            }
        })
        .collect()
}

/// Positions of the live submits waiting for a slot, oldest wait first.
fn slot_positions(
    records: &[(SubmitProgressRecord, bool)],
    now_ms: i64,
) -> Vec<(i64, WaitPosition)> {
    let live = records.iter().filter(|(_, live)| *live).map(|(r, _)| r);
    let holders = live
        .clone()
        .filter(|record| record.phase == PHASE_VERIFYING)
        .map(|record| SlotHolder {
            session_id: record.session_id,
            held_for_ms: now_ms.saturating_sub(record.phase_started_at_ms),
            last_progress: record.last_progress.clone(),
        })
        .collect::<Vec<_>>();
    let mut waiting = live
        .filter(|record| record.phase == PHASE_WAITING_FOR_SLOT)
        .collect::<Vec<_>>();
    waiting.sort_by_key(|record| (record.phase_started_at_ms, record.session_id));
    let count = waiting.len();
    waiting
        .into_iter()
        .enumerate()
        .map(|(index, record)| {
            (
                record.session_id,
                WaitPosition {
                    position: index + 1,
                    waiting: count,
                    holders: holders.clone(),
                },
            )
        })
        .collect()
}

pub(super) fn read_records(main_root: &Path) -> Vec<SubmitProgressRecord> {
    let Ok(entries) = std::fs::read_dir(submits_dir(main_root)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
        .collect()
}
