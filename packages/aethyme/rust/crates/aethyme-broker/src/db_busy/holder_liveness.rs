//! Whether a recorded holder process is still the writer.

use super::*;

/// The record's process is the one running now: alive, and, when the record
/// carries a start token, started at that same time (not a reused pid).
pub(super) fn holder_process_matches(holder: &WriterHolder) -> bool {
    if !process_alive(holder.pid) {
        return false;
    }
    match holder.start {
        Some(recorded) => {
            i32::try_from(holder.pid)
                .ok()
                .and_then(crate::gates::process_start_time)
                == Some(recorded)
        }
        None => true,
    }
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    crate::blockers::process_alive(i64::from(pid))
}

#[cfg(not(unix))]
fn process_alive(_pid: u32) -> bool {
    true
}
