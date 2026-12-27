//! What became of the tick's process.

use super::*;

/// Decide from the signal probe and, when asked, the native process table
/// (`table_proves_gone(start)`; `None` when the table cannot be read or the
/// start is unknown) what is known about the tick's process.
pub(super) fn decide_tick_process(
    signal: SignalAnswer,
    process_started_ms: Option<i64>,
    table_proves_gone: impl FnOnce(i64) -> Option<bool>,
) -> TickProcess {
    if signal == SignalAnswer::NoSuchProcess {
        return TickProcess::Gone;
    }
    match process_started_ms.and_then(table_proves_gone) {
        Some(true) => TickProcess::Gone,
        Some(false) => TickProcess::Alive,
        None if signal == SignalAnswer::Exists => TickProcess::Alive,
        None => TickProcess::Unverified,
    }
}

/// The cause hint and the person's action for a blocked tick. On macOS the
/// usual cause is a privacy consent: consent is bound to the binary's code
/// identity, which each managed runtime version changes, and a launchd job
/// waits on the request without showing anyone a dialog.
pub(super) const TICK_BLOCKED_CAUSE: &str = "the tick has written neither a pass nor an error since it started and its process still exists; on macOS this is most often a pending privacy consent for the service's runtime binary (a new code identity with each version) to read a removable or protected volume, which a launchd job waits on without showing anyone a dialog";

pub(super) const TICK_BLOCKED_ACTION: &str = "answer the pending privacy prompt, or allow the service's runtime in System Settings > Privacy & Security (Files and Folders > Removable Volumes, or Full Disk Access); launchd starts no further tick while this one runs, so scheduled sweeps stay stopped until then";

pub(super) const TICK_UNVERIFIED_CAUSE: &str = "the tick has written neither a pass nor an error since it started, and its process could not be checked from this process (the signal probe and the native process listing gave no answer, as inside a sandbox)";

pub(super) const TICK_UNVERIFIED_ACTION: &str = "run `aethyme broker gc service status --json` from a terminal outside any sandbox to see whether the tick is blocked";

pub(super) const TICK_ENDED_CAUSE: &str = "the tick process is gone and wrote neither a pass nor an error (killed or crashed); the next interval starts a new tick";
