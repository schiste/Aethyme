//! Finding the unanswered tick's process.

use super::*;

/// Read the service's receipts for a tick that started and never answered.
/// Files only, plus `alive` for the recorded pid and process start.
pub(super) fn unanswered_tick(
    directory: &Path,
    uid: u32,
    now_unix_ms: u64,
    alive: impl Fn(u32, Option<i64>) -> TickProcess,
) -> Option<UnansweredTick> {
    let started = read_bounded_json(&directory.join(TICK_STARTED_RECEIPT), uid)?;
    let started_at_unix_ms = started.get("started_at_unix_ms")?.as_u64()?;
    let (error_at, pass_at) = tick_timestamps(directory, uid);
    if !tick_unanswered(started_at_unix_ms, error_at, pass_at, now_unix_ms) {
        return None;
    }
    let pid = started
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok());
    let process_started = started
        .get("process_started_at_unix_ms")
        .and_then(Value::as_i64);
    Some(UnansweredTick {
        started_at_unix_ms,
        pid,
        process: pid.map(|pid| alive(pid, process_started)),
    })
}

/// Set once the native process listing failed or was refused in this
/// process: later checks answer from the signal probe alone.
pub(super) static NATIVE_TABLE_UNAVAILABLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// What this process can tell about the tick's process: signal 0, then,
/// when its start was recorded, the native process listing (never a `ps`
/// child, never a timeout; a failure is latched for the process). Only
/// called for a tick already unanswered for a full interval.
pub(super) fn tick_process(pid: u32, process_started_ms: Option<i64>) -> TickProcess {
    use std::sync::atomic::Ordering;
    decide_tick_process(signal_probe(pid), process_started_ms, |started| {
        if NATIVE_TABLE_UNAVAILABLE.load(Ordering::Relaxed) {
            return None;
        }
        let Some(table) = crate::session_holder::ProcessTable::observe_native() else {
            NATIVE_TABLE_UNAVAILABLE.store(true, Ordering::Relaxed);
            return None;
        };
        Some(table.proves_gone(i64::from(pid), started))
    })
}
