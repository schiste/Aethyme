//! Whether a gate's process group is gone.

use super::*;

/// This is an absence probe, never a signal to a possibly recycled group.
/// Deliberately escaping the command's process group is outside the cooperative
/// gate contract. A positive observation or any other error remains unknown.
pub(crate) fn gate_process_group_absent(process_group: i32) -> bool {
    if process_group == 0 {
        return true;
    }
    if process_group < 0 {
        return false;
    }
    let deadline = Instant::now() + Duration::from_millis(200);
    process_group_absent_by(deadline, || {
        // SAFETY: signal zero only probes the integer process-group identifier.
        // It does not stop any process, including a group that reused the id.
        if unsafe { libc::killpg(process_group, 0) } == 0 {
            None
        } else {
            std::io::Error::last_os_error().raw_os_error()
        }
    })
}

/// Poll `probe` (a signal-zero probe of a process group: `None` when the
/// group exists, otherwise the errno) until `deadline`. Only `ESRCH` proves
/// the group gone. `EPERM` and `EINTR` prove nothing (on macOS a group whose
/// last member is exiting, or is a zombie, answers `EPERM`), so polling goes
/// on; any other error, or the deadline, leaves it unproven.
pub(super) fn process_group_absent_by(
    deadline: Instant,
    mut probe: impl FnMut() -> Option<i32>,
) -> bool {
    loop {
        match probe() {
            Some(libc::ESRCH) => return true,
            None | Some(libc::EPERM | libc::EINTR) => {}
            Some(_) => return false,
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn request_resource_stop(
    stop_requested: &std::sync::atomic::AtomicBool,
    error_slot: &std::sync::Mutex<Option<String>>,
    message: String,
) {
    {
        let mut slot = error_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(bounded_gate_diagnostic(message));
        }
    }
    stop_requested.store(true, std::sync::atomic::Ordering::Release);
}
