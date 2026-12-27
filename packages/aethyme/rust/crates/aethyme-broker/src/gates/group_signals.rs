//! Signalling a gate's process group.

use super::*;

pub(crate) fn signal_owned_process_group(process_group: i32, signal: i32) -> std::io::Result<()> {
    // SAFETY: callers invoke this only while the owned leader is unreaped
    // (running, or exited and observed with `WNOWAIT` but not yet waited
    // for): its process, or its zombie, keeps the process-group ID reserved,
    // so the signal cannot reach a group that reused the ID.
    let result = unsafe { libc::killpg(process_group, signal) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

pub(super) fn signal_group_and_note(
    signal_group: &mut impl FnMut(i32, i32) -> std::io::Result<()>,
    process_group: i32,
    signal: i32,
    collector: &std::sync::Arc<std::sync::Mutex<bounded_log::BoundedGateLog>>,
) {
    if let Err(error) = signal_group(process_group, signal) {
        let message = format!("aethyme: could not signal owned gate process group: {error}\n");
        collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .write_note(message.as_bytes());
    }
}
