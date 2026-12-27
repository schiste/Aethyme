//! Process identity for things environments start (#1222).
//!
//! A pid alone is not an identity: once a process exits its pid is recycled,
//! and signalling the recycled pid hits an unrelated process. Identity here is
//! `(pid, pgid, start_time)`, captured right after spawn, and `observe` only
//! ever answers `Alive` when all three still match. Everything else is
//! `Gone` (provably absent) or `Unproven` (something answers, but nothing
//! proves it is ours). Callers signal only `Alive`; `Unproven` is quarantined
//! and reported, never signalled.
//!
//! This generalises `console_holder_identity`, which compares a holder's start
//! time with its lease's grant time.

use serde::{Deserialize, Serialize};

mod observation;
mod presence;

pub(crate) use presence::group_exists;
#[cfg(test)]
use presence::presence_from_kill;
use presence::{observe_pid_start_time, process_presence};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: i32,
    pub pgid: i32,
    /// Opaque, comparable only on this host (`gates::process_start_time`).
    pub start_time: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    /// The recorded pid is running with the recorded start time.
    Alive,
    /// Neither the recorded process nor any member of its group exists.
    Gone,
    /// Something exists at the recorded pid or group, but its identity does
    /// not match or cannot be read. Never signal it.
    Unproven,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessPresence {
    Present,
    Absent,
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::{Observation, ProcessPresence, observe_pid_start_time, presence_from_kill};

    #[test]
    fn unavailable_or_ambiguous_process_probes_are_not_absence_proof() {
        assert_eq!(
            observe_pid_start_time(42, None, ProcessPresence::Unknown),
            Observation::Unproven
        );
        assert_eq!(
            observe_pid_start_time(42, None, ProcessPresence::Present),
            Observation::Unproven
        );
        assert_eq!(
            observe_pid_start_time(42, Some(43), ProcessPresence::Absent),
            Observation::Unproven
        );
        assert_eq!(
            observe_pid_start_time(42, None, ProcessPresence::Absent),
            Observation::Gone
        );
    }

    #[test]
    fn only_esrch_is_process_absence_proof() {
        assert_eq!(
            presence_from_kill(-1, Some(libc::ESRCH)),
            ProcessPresence::Absent
        );
        assert_eq!(
            presence_from_kill(-1, Some(libc::EPERM)),
            ProcessPresence::Present
        );
        assert_eq!(
            presence_from_kill(-1, Some(libc::EACCES)),
            ProcessPresence::Unknown
        );
    }
}
