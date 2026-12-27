//! Asking the kernel whether a process or group exists.

use super::{Observation, ProcessPresence};

pub(super) fn observe_pid_start_time(
    recorded_start: u64,
    observed_start: Option<u64>,
    presence: ProcessPresence,
) -> Observation {
    match observed_start {
        Some(start) if start == recorded_start => Observation::Alive,
        Some(_) => Observation::Unproven,
        None => match presence {
            ProcessPresence::Absent => Observation::Gone,
            ProcessPresence::Present | ProcessPresence::Unknown => Observation::Unproven,
        },
    }
}

pub(super) fn presence_from_kill(result: i32, errno: Option<i32>) -> ProcessPresence {
    if result == 0 || errno == Some(libc::EPERM) {
        ProcessPresence::Present
    } else if errno == Some(libc::ESRCH) {
        ProcessPresence::Absent
    } else {
        ProcessPresence::Unknown
    }
}

pub(super) fn process_presence(pid: i32) -> ProcessPresence {
    if pid <= 0 {
        return ProcessPresence::Unknown;
    }
    // SAFETY: signal 0 performs only the existence and permission check.
    let result = unsafe { libc::kill(pid, 0) };
    presence_from_kill(result, std::io::Error::last_os_error().raw_os_error())
}

pub(crate) fn group_exists(pgid: i32) -> bool {
    if pgid <= 0 {
        return false;
    }
    // SAFETY: signal 0 performs only the existence and permission check.
    let result = unsafe { libc::killpg(pgid, 0) };
    presence_from_kill(result, std::io::Error::last_os_error().raw_os_error())
        != ProcessPresence::Absent
}
