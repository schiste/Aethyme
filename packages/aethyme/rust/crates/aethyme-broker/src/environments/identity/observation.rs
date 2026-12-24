//! Capturing and observing a process identity.

use super::{
    Observation, ProcessIdentity, ProcessPresence, group_exists, observe_pid_start_time,
    process_presence,
};

impl ProcessIdentity {
    /// Capture the identity of a running process. `None` if it has already
    /// exited or the platform cannot report a start time.
    pub fn capture(pid: i32) -> Option<Self> {
        if pid <= 0 {
            return None;
        }
        let start_time = crate::gates::process_start_time(pid)?;
        // SAFETY: getpgid has no memory-safety preconditions.
        let pgid = unsafe { libc::getpgid(pid) };
        if pgid <= 0 {
            return None;
        }
        Some(Self {
            pid,
            pgid,
            start_time,
        })
    }

    pub fn observe(&self) -> Observation {
        match self.observe_process() {
            Observation::Alive => {
                // SAFETY: getpgid has no memory-safety preconditions.
                let pgid = unsafe { libc::getpgid(self.pid) };
                if pgid == self.pgid {
                    Observation::Alive
                } else {
                    Observation::Unproven
                }
            }
            Observation::Unproven => Observation::Unproven,
            Observation::Gone if group_exists(self.pgid) => {
                // The leader exited but members of a group with that id
                // remain. A new process cannot reuse a pgid while any member
                // lives, but the leader's start time is gone, so ownership
                // can no longer be proven from here.
                Observation::Unproven
            }
            Observation::Gone => Observation::Gone,
        }
    }

    /// Observe only the recorded PID and start time. Busy `env exec` markers
    /// intentionally use this narrower proof because their command shares
    /// the invoking process group, which can outlive the command.
    pub(crate) fn observe_process(&self) -> Observation {
        let observed_start = crate::gates::process_start_time(self.pid);
        let presence = if observed_start.is_none() {
            process_presence(self.pid)
        } else {
            ProcessPresence::Unknown
        };
        observe_pid_start_time(self.start_time, observed_start, presence)
    }
}
