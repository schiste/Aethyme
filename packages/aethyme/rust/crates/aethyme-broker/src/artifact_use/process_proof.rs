//! Proving that a recorded process and its group are gone.

use super::*;

/// Whether the recorded process and every member of its process group are
/// proven gone: the pid is absent or now belongs to a process with another
/// start token, and a signal-zero probe of the group answers `ESRCH`, with
/// the identity checked again after the group probe, as marker
/// reconciliation proves a producer gone. A recorded identity without a
/// usable start token, a process that cannot be inspected, a group still
/// present (or one that reused the id), and every non-Unix host prove
/// nothing. Sends no signal.
pub(crate) fn process_and_group_proven_gone(process: &ProcessStartIdentity) -> bool {
    if validate_reconciliation_process_identity(process).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        if !matches!(
            observe_process_identity(process),
            ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused
        ) {
            return false;
        }
        let process_group_absent = crate::gates::gate_process_group_absent(process.process_group);
        process_and_group_proof_allows_removal(
            observe_process_identity(process),
            process_group_absent,
        )
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub(super) fn process_and_group_proof_allows_removal(
    process: ProcessIdentityObservation,
    process_group_absent: bool,
) -> bool {
    process_group_absent
        && matches!(
            process,
            ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused
        )
}

pub(super) fn validate_reconciliation_process_identity(
    process: &ProcessStartIdentity,
) -> Result<(), &'static str> {
    if process.pid <= 1 || process.process_group <= 1 {
        return Err("recorded PID or process group is invalid");
    }
    if process.start_time.is_none() {
        return Err("recorded process start token is unavailable");
    }
    let expected_clock = if cfg!(target_os = "macos") {
        Some("macos_epoch_microseconds")
    } else if cfg!(target_os = "linux") {
        Some("linux_clock_ticks")
    } else {
        None
    };
    if expected_clock != Some(process.start_time_clock.as_str()) {
        return Err("recorded process start-token clock is unsupported");
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn observe_process_identity(
    process: &ProcessStartIdentity,
) -> ProcessIdentityObservation {
    // Callers validate PID and clock before reaching this non-signalling probe.
    // SAFETY: signal zero observes the process id and sends no signal.
    let result = unsafe { libc::kill(process.pid, 0) };
    if result != 0 {
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::ESRCH) => return ProcessIdentityObservation::Absent,
            Some(libc::EPERM) => {}
            _ => return ProcessIdentityObservation::Unknown,
        }
    }
    classify_process_start_observation(
        process.start_time,
        &process.start_time_clock,
        process_start_token(process.pid),
    )
}
