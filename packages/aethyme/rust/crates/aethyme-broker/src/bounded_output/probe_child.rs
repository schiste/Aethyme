//! The owned probe child.

use super::*;

#[cfg(unix)]
pub(super) struct OwnedProbeChild {
    pub(super) child: Child,
    pub(super) process_group: i32,
    pub(super) reaped: bool,
    pub(super) ownership_uncertain: bool,
}

#[cfg(unix)]
impl OwnedProbeChild {
    pub(super) fn new(child: Child, process_group: i32) -> Self {
        Self {
            child,
            process_group,
            reaped: false,
            ownership_uncertain: false,
        }
    }

    pub(super) fn leader_exited_without_reaping(&mut self) -> io::Result<bool> {
        leader_exited_unreaped(self.child.id()).inspect_err(|error| {
            // ECHILD means another waiter released our process-group anchor.
            // Other waitid failures do not reap, so Drop can still clean up
            // while this Child remains the sole owner.
            self.ownership_uncertain = error.raw_os_error() == Some(libc::ECHILD);
        })
    }

    /// After the leader exited (observed with `WNOWAIT`, so it is still
    /// unreaped): send the group one `SIGKILL` while the leader's zombie
    /// still reserves the group id, so the signal can reach only this
    /// group, then reap the leader. No TERM and no grace period: the
    /// children of a listing need no cooperative shutdown, and a normal
    /// completion pays no sleep. `ESRCH`/`EPERM` from that kill (nothing
    /// left to signal, or only the zombie leader) are counted and never
    /// retried after the reap. Only when the group is still present after
    /// the reap (killed members not yet gone) does it wait, bounded, for
    /// them to exit. The leader's exit status is returned unchanged.
    pub(super) fn reap_exited_leader_and_settle_group(&mut self) -> io::Result<ExitStatus> {
        if self.reaped {
            return Err(io::Error::other("owned profile probe was already reaped"));
        }
        let mut kill_error = None;
        if !self.ownership_uncertain {
            match crate::gates::signal_owned_process_group(self.process_group, libc::SIGKILL) {
                Ok(()) => {}
                Err(error) if matches!(error.raw_os_error(), Some(libc::ESRCH | libc::EPERM)) => {
                    crate::phase_telemetry::add(
                        "owned_group_kill_after_exit_refused",
                        Duration::ZERO,
                    );
                }
                Err(error) => kill_error = Some(error),
            }
        }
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
        // Probe only (signal zero): it never signals a group that reused
        // the id after the reap.
        // SAFETY: signal zero only probes the process-group identifier.
        let absent = unsafe { libc::killpg(self.process_group, 0) } != 0
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if absent && kill_error.is_none() {
            return Ok(status);
        }
        crate::phase_telemetry::add("owned_group_members_after_exit", Duration::ZERO);
        validate_owned_probe_cleanup(
            self.reaped,
            Ok(absent || group_absent_within(self.process_group, OWNED_GROUP_SETTLE)),
            None,
            kill_error,
        )?;
        Ok(status)
    }
}

#[cfg(unix)]
impl Drop for OwnedProbeChild {
    fn drop(&mut self) {
        if !self.reaped && !self.ownership_uncertain {
            crate::warn_unrecorded(
                "cleanup owned profile probe group",
                self.terminate_and_reap().map(|_| ()),
            );
        }
    }
}
