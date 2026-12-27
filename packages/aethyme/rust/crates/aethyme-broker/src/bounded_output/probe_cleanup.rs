//! Settling and validating the probe's group.

use super::*;

#[cfg(unix)]
impl OwnedProbeChild {
    pub(super) fn terminate_and_reap(&mut self) -> io::Result<ExitStatus> {
        if self.reaped {
            return Err(io::Error::other("owned profile probe was already reaped"));
        }

        let mut term_error = None;
        let mut kill_error = None;
        if !self.ownership_uncertain {
            if let Err(error) =
                crate::gates::signal_owned_process_group(self.process_group, libc::SIGTERM)
                && error.raw_os_error() != Some(libc::ESRCH)
            {
                term_error = Some(error);
            }
            // Keep the leader unreaped throughout this grace period, even if
            // it already exited. Its zombie still anchors the group ID while
            // cooperative descendants handle TERM.
            std::thread::sleep(Duration::from_millis(75));
            if let Err(error) =
                crate::gates::signal_owned_process_group(self.process_group, libc::SIGKILL)
                && error.raw_os_error() != Some(libc::ESRCH)
            {
                kill_error = Some(error);
            }
        }

        // Never block in `Child::wait` unless WNOWAIT has already observed
        // exit. A SIGKILLed process can remain stuck in uninterruptible kernel
        // work; in that case this bounded cleanup reports uncertainty instead
        // of waiting indefinitely or signaling again from Drop.
        let reap_deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match self.leader_exited_without_reaping() {
                Ok(true) => {
                    let status = match self.child.wait() {
                        Ok(status) => {
                            self.reaped = true;
                            status
                        }
                        Err(error) => {
                            self.ownership_uncertain = true;
                            return Err(error);
                        }
                    };
                    let final_group_absence =
                        Ok(group_absent_within(self.process_group, OWNED_GROUP_SETTLE));
                    validate_owned_probe_cleanup(
                        self.reaped,
                        final_group_absence,
                        term_error,
                        kill_error,
                    )?;
                    return Ok(status);
                }
                Ok(false) if Instant::now() < reap_deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(false) => {
                    self.ownership_uncertain = true;
                    return Err(io::Error::other(
                        "owned profile probe leader did not exit before cleanup deadline",
                    ));
                }
                Err(error) => {
                    self.ownership_uncertain = true;
                    return Err(error);
                }
            }
        }
    }
}

/// How long SIGKILLed members of an owned group get to finish exiting after
/// the leader is reaped. A member in uninterruptible I/O (a build writing a
/// virtualenv to a slow disk) dies only when that I/O returns; 200 ms was not
/// enough and failed shared-environment redeploys with "process group
/// remained after reaping" (#1524). No signal is sent again: the group ID is
/// still reserved by its members, and every member already received SIGKILL.
#[cfg(unix)]
pub(super) const OWNED_GROUP_SETTLE: Duration = Duration::from_secs(3);

#[cfg(unix)]
pub(super) fn group_absent_within(process_group: i32, settle: Duration) -> bool {
    let deadline = Instant::now() + settle;
    loop {
        if crate::gates::gate_process_group_absent(process_group) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
pub(super) fn validate_owned_probe_cleanup(
    leader_reaped: bool,
    final_group_absence: io::Result<bool>,
    term_error: Option<io::Error>,
    kill_error: Option<io::Error>,
) -> io::Result<()> {
    if !leader_reaped {
        return Err(io::Error::other(
            "owned profile probe group absence was checked before reaping its leader",
        ));
    }

    let signal_errors = [("SIGTERM", term_error), ("SIGKILL", kill_error)]
        .into_iter()
        .filter_map(|(signal, error)| error.map(|error| format!("{signal}: {error}")))
        .collect::<Vec<_>>();
    let signal_note = if signal_errors.is_empty() {
        String::new()
    } else {
        format!(" (signal errors: {})", signal_errors.join(", "))
    };

    match final_group_absence {
        // A signal error is discharged only after the leader has been reaped
        // and the final group-absence probe succeeds.
        Ok(true) => Ok(()),
        Ok(false) => Err(io::Error::other(format!(
            "owned profile probe process group remained after reaping{signal_note}"
        ))),
        Err(error) => Err(io::Error::other(format!(
            "could not prove owned profile probe process group absent after reaping: {error}{signal_note}"
        ))),
    }
}

/// Whether the unreaped child `pid` has exited, observed with `WNOWAIT` so
/// the child stays unreaped: its zombie keeps reserving its process-group id,
/// so a group it leads can still be signalled without reaching a group that
/// reused the id. An interrupted probe answers `false`.
#[cfg(unix)]
pub(super) fn leader_exited_unreaped(pid: u32) -> io::Result<bool> {
    // SAFETY: an all-zero siginfo_t is a valid output buffer for waitid.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: the caller owns the unreaped child and WNOWAIT observes its
    // exit without releasing the process-group identity.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result == 0 {
        return Ok(info.si_signo != 0);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::Interrupted {
        return Ok(false);
    }
    Err(error)
}
