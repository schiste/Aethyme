//! Stopping the deadline child's group.

use super::*;

#[cfg(unix)]
pub(super) fn stop_owned_deadline_group(child: &mut Child) -> io::Result<ExitStatus> {
    let _span = crate::phase_telemetry::span("deadline_group_stop");
    let process_group = child.id() as i32;
    stop_owned_deadline_group_with(child, process_group, leader_exited_unreaped)
}

/// [`stop_owned_deadline_group`] with the exit probe injected, so tests can
/// make it fail. Only `ECHILD` from the probe means the leader was reaped
/// elsewhere and may no longer reserve the group id: from then on no group
/// signal is sent. Any other probe error leaves the child unreaped, so it
/// still anchors its group and the group is still stopped.
#[cfg(unix)]
pub(super) fn stop_owned_deadline_group_with(
    child: &mut Child,
    process_group: i32,
    mut exited: impl FnMut(u32) -> io::Result<bool>,
) -> io::Result<ExitStatus> {
    let unanchored = |error: &io::Error| error.raw_os_error() == Some(libc::ECHILD);
    let already_exited = match exited(child.id()) {
        Ok(exited) => exited,
        Err(error) if unanchored(&error) => {
            // Reaped elsewhere: signalling the group could reach a group
            // that reused the id. Signal nothing; the wait returns at once.
            crate::phase_telemetry::add("deadline_group_kill_unanchored", Duration::ZERO);
            return child.wait().map_err(|_| error);
        }
        Err(_) => {
            // Not reaped, so still anchored: stop it as if still running.
            crate::phase_telemetry::add("deadline_group_exit_probe_failed", Duration::ZERO);
            false
        }
    };
    signal_deadline_group(process_group, libc::SIGTERM);
    let mut exited_on_term = false;
    if !already_exited {
        let grace_end = Instant::now() + DEADLINE_GROUP_TERM_GRACE;
        while Instant::now() < grace_end {
            std::thread::sleep(Duration::from_millis(10));
            match exited(child.id()) {
                Ok(true) => {
                    exited_on_term = true;
                    break;
                }
                Ok(false) => {}
                Err(error) if unanchored(&error) => {
                    crate::phase_telemetry::add("deadline_group_kill_unanchored", Duration::ZERO);
                    return child.wait().map_err(|_| error);
                }
                // Not reaped: keep waiting out the grace, then SIGKILL.
                Err(_) => {}
            }
        }
    }
    // Still anchored by the unreaped leader: this reaches only the group it
    // leads, including members that ignored `SIGTERM` or that the leader
    // left behind when it exited.
    signal_deadline_group(process_group, libc::SIGKILL);
    let status = child.wait()?;
    crate::phase_telemetry::add(
        if already_exited {
            "deadline_group_kill_already_gone"
        } else if exited_on_term {
            "deadline_group_kill_exited_on_term"
        } else {
            "deadline_group_kill_needed_kill"
        },
        Duration::ZERO,
    );
    // Probe only (signal zero): a member in uninterruptible I/O dies when
    // that I/O returns, and nothing is signalled again after the reap.
    if !crate::gates::gate_process_group_absent(process_group) {
        crate::phase_telemetry::add("deadline_group_kill_members_remained", Duration::ZERO);
    }
    Ok(status)
}

/// Signal a deadline group whose leader is unreaped. `ESRCH` (nothing left)
/// and `EPERM` (on macOS, a group holding only the zombie leader) are the
/// expected answers once everything has exited.
#[cfg(unix)]
fn signal_deadline_group(process_group: i32, signal: i32) {
    match crate::gates::signal_owned_process_group(process_group, signal) {
        Ok(()) => {}
        Err(error) if matches!(error.raw_os_error(), Some(libc::ESRCH | libc::EPERM)) => {}
        Err(_) => crate::phase_telemetry::add("deadline_group_signal_failed", Duration::ZERO),
    }
}
