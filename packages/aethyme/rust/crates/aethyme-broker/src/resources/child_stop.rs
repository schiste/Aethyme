//! Stopping the child after the lease authority is lost.

use super::*;

#[cfg(unix)]
pub(super) fn signal_unreaped_process_group(
    process: &ResourceChild,
    signal: libc::c_int,
) -> std::io::Result<()> {
    // This helper is called only after a bounded `try_wait` loop observed the
    // leader unreaped. Its pid still names the original group and cannot have
    // been reused; no delivered signal is sent after `try_wait` reports exit.
    // SAFETY: the group was created by `process_group(0)` before spawn, and
    // `killpg` takes both values without dereferencing crate-owned memory.
    if unsafe { libc::killpg(process.child.id() as libc::pid_t, signal) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn kill_unreaped_child(process: &mut ResourceChild) -> std::io::Result<()> {
    // This library can be compiled on platforms where this broker CLI is not
    // supported. `Child::kill` is bounded and targets only the owned child.
    process.child.kill()
}

pub(super) fn terminate_after_authority_loss<F>(
    process: &mut ResourceChild,
    event: &mut F,
) -> std::io::Result<Option<std::process::ExitStatus>>
where
    F: FnMut(&str),
{
    #[cfg(unix)]
    {
        event("sending SIGTERM to the still-owned supervised process group");
        if let Err(error) = signal_unreaped_process_group(process, libc::SIGTERM) {
            event(&format!("SIGTERM request failed: {error}"));
        }
    }
    #[cfg(not(unix))]
    {
        event("force-killing the still-owned supervised child on this platform");
        if let Err(error) = kill_unreaped_child(process) {
            event(&format!("direct-child kill request failed: {error}"));
        }
    }

    if let Some(status) = wait_for_child_exit(process, AUTHORITY_LOSS_TERM_GRACE)? {
        return Ok(Some(status));
    }

    #[cfg(unix)]
    let signal_error = {
        // `wait_for_child_exit` ended with `try_wait() == None`, so the leader
        // remains unreaped. Only now escalate, and never signal this group once
        // a status has been collected.
        event("SIGTERM grace expired; sending SIGKILL to the unreaped process group");
        let result = signal_unreaped_process_group(process, libc::SIGKILL);
        if let Err(error) = &result {
            event(&format!("SIGKILL request failed: {error}"));
        }
        result.err()
    };
    #[cfg(not(unix))]
    let signal_error = {
        event("direct-child kill grace expired; retrying kill while it remains unreaped");
        let result = kill_unreaped_child(process);
        if let Err(error) = &result {
            event(&format!("direct-child kill retry failed: {error}"));
        }
        result.err()
    };

    let status = wait_for_child_exit(process, AUTHORITY_LOSS_KILL_GRACE)?;
    match (status, signal_error) {
        (None, Some(error)) => Err(error),
        (status, _) => Ok(status),
    }
}

pub(super) fn quarantine_run_lease_observed<O>(
    coordinator: &mut HostResourceCoordinator,
    grant: &HostResourceGrant,
    observe_phase: &mut O,
) -> Result<HostResourceLease, HostResourceError>
where
    O: FnMut(&'static str, u128),
{
    let started = std::time::Instant::now();
    let result = coordinator.quarantine(
        &grant.lease.lease_id,
        grant.lease.generation,
        &grant.ownership_token,
    );
    observe_phase("lease_finalization", started.elapsed().as_millis());
    result
}
