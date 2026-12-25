//! Which process a signal may target.

use super::*;

/// Why a recorded gate process group must not be signalled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SignalRefusal {
    /// 0 is the caller's own group and 1 is init's; a negative value is not
    /// a group at all. None of them is a gate.
    ReservedGroup(i32),
    /// The pidfile predates start-time recording, so the PID's identity
    /// cannot be proven.
    UnrecordedStartTime,
    /// No live process has the recorded PID.
    ProcessGone,
    /// The PID was reused by a different process.
    StartTimeMismatch { recorded: u64, live: u64 },
}

/// The process group to signal for `record`, or why signalling it would be
/// unsafe. `live_start` is the current start time of the recorded leader.
///
/// A crash leaves a pidfile behind, and the kernel reuses PIDs; signalling a
/// stale pgid unchecked can terminate a stranger's process group.
pub(super) fn signal_target(
    record: &GatePidRecord,
    live_start: Option<u64>,
) -> Result<i32, SignalRefusal> {
    if record.pgid <= 1 {
        return Err(SignalRefusal::ReservedGroup(record.pgid));
    }
    let recorded = record.start.ok_or(SignalRefusal::UnrecordedStartTime)?;
    let live = live_start.ok_or(SignalRefusal::ProcessGone)?;
    if live != recorded {
        return Err(SignalRefusal::StartTimeMismatch { recorded, live });
    }
    Ok(record.pgid)
}

/// When `pid` started, in milliseconds since the epoch, on platforms whose
/// start time is wall-clock (macOS). `None` elsewhere, or when the process
/// does not exist.
pub(crate) fn process_started_at_ms(pid: i32) -> Option<i64> {
    if cfg!(target_os = "macos") {
        process_start_time(pid).and_then(|micros| i64::try_from(micros / 1_000).ok())
    } else {
        None
    }
}
