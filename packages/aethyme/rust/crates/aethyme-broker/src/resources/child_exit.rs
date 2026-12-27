//! Observing the resource child.

use super::*;

pub(super) struct ResourceChild {
    pub(super) child: std::process::Child,
    #[cfg(unix)]
    pub(super) signals: BlockedSignals,
}

/// The command leader's exit status and the best available observation of its
/// original process group after the leader has been reaped.
///
/// On Unix this observes only the group created for the direct child. A
/// descendant that deliberately leaves the group, for example with `setsid`
/// or `setpgid`, is outside this bounded quiescence check. Other platforms
/// cannot observe that group and therefore report `Unknown` rather than claim
/// it is gone.
pub(super) struct SupervisedProcessCompletion {
    pub(super) status: std::process::ExitStatus,
    pub(super) process_group: ProcessGroupObservation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProcessGroupObservation {
    Absent,
    Present,
    Unknown,
}

impl ProcessGroupObservation {
    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Absent => "was observed absent",
            Self::Present => "is still present",
            Self::Unknown => "could not be confirmed absent",
        }
    }
}

pub(super) fn process_completion(
    process: &ResourceChild,
    status: std::process::ExitStatus,
) -> SupervisedProcessCompletion {
    SupervisedProcessCompletion {
        status,
        process_group: observe_owned_process_group(process.child.id()),
    }
}

#[cfg(unix)]
fn observe_owned_process_group(process_group_id: u32) -> ProcessGroupObservation {
    // The group leader has already been reaped. Signal 0 only probes whether
    // this numeric process group exists; never send a delivered signal after
    // reaping, when the identifier could eventually be reused.
    // SAFETY: `killpg` takes the group id and signal by value and dereferences
    // no memory owned by this crate. Signal 0 queries existence without
    // delivering a signal.
    let result = unsafe { libc::killpg(process_group_id as libc::pid_t, 0) };
    if result == 0 {
        ProcessGroupObservation::Present
    } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        ProcessGroupObservation::Absent
    } else {
        ProcessGroupObservation::Unknown
    }
}

#[cfg(not(unix))]
fn observe_owned_process_group(_process_group_id: u32) -> ProcessGroupObservation {
    // The broker CLI is not supported on Windows, and this platform has no
    // process-group observation here. Do not convert lack of proof into
    // quiescence if the library is compiled or used independently.
    ProcessGroupObservation::Unknown
}
