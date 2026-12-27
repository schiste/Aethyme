//! Spawning and supervising the resource process.

use super::*;

pub(super) fn spawn_resource_process(
    command: &[String],
    cwd: &Path,
    grant: &HostResourceGrant,
    environment: &BTreeMap<String, String>,
) -> std::io::Result<ResourceChild> {
    #[cfg(unix)]
    use std::os::unix::process::CommandExt as _;

    #[cfg(unix)]
    let signals = BlockedSignals::new()?;
    let mut process = std::process::Command::new(&command[0]);
    process
        .args(&command[1..])
        .current_dir(cwd)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit());
    for (key, value) in environment {
        process.env(key, value);
    }
    // The coordinator owns allocation variables; supplemental values may add
    // a consumer contract but must not be able to make the child report a
    // different port, namespace, slot, or lease generation.
    for (key, value) in grant.environment() {
        process.env(key, value);
    }
    #[cfg(unix)]
    {
        let previous = signals.previous;
        process.process_group(0);
        // SAFETY: the closure runs in the child between fork and exec. It
        // restores the signal mask that `BlockedSignals::new` recorded in the
        // parent and converts errno into an `io::Error`; it allocates, locks
        // nothing, and runs no Rust destructor, so it is async-signal-safe.
        unsafe {
            process.pre_exec(move || {
                if libc::pthread_sigmask(libc::SIG_SETMASK, &previous, std::ptr::null_mut()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let child = process.spawn()?;
    Ok(ResourceChild {
        child,
        #[cfg(unix)]
        signals,
    })
}

pub(super) fn supervise_process<F, O>(
    coordinator: &mut HostResourceCoordinator,
    grant: &mut HostResourceGrant,
    ttl_seconds: u64,
    process: &mut ResourceChild,
    event: &mut F,
    observe_phase: &mut O,
) -> Result<SupervisedProcessCompletion, HostResourceRunError>
where
    F: FnMut(&str),
    O: FnMut(&'static str, u128),
{
    let renewal_interval = std::time::Duration::from_secs((ttl_seconds / 3).max(1));
    let mut next_renewal = std::time::Instant::now() + renewal_interval;
    loop {
        let status = match process.child.try_wait() {
            Ok(status) => status,
            Err(source) => {
                return Err(quarantine_unconfirmed_termination(
                    coordinator,
                    grant,
                    format!(
                        "failed to observe child exit; the child may still be running: {source}"
                    ),
                    event,
                    observe_phase,
                ));
            }
        };
        if let Some(status) = status {
            return Ok(process_completion(process, status));
        }
        #[cfg(unix)]
        if let Some(signal) = process.signals.pending() {
            event(&format!(
                "forwarding signal {signal} to supervised process group"
            ));
            // SAFETY: `process_group(0)` was called before spawn, so the child
            // leads a new process group whose id is its pid, and `child` is
            // still live here. `killpg` takes both by value and dereferences
            // nothing this crate owns.
            unsafe {
                libc::killpg(process.child.id() as i32, signal);
            }
        }
        if std::time::Instant::now() >= next_renewal {
            match coordinator.renew(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
                ttl_seconds,
            ) {
                Ok(lease) => {
                    grant.lease = lease;
                    next_renewal = std::time::Instant::now() + renewal_interval;
                }
                Err(error) if now_ms().saturating_add(1_000) < grant.lease.expires_at => {
                    event(&format!("resource renewal retry: {error}"));
                    next_renewal =
                        std::time::Instant::now() + std::time::Duration::from_millis(250);
                }
                Err(error) => {
                    event(&format!(
                        "resource authority lost; terminating process group: {error}"
                    ));
                    grant.lease.state = HostLeaseState::Quarantined;
                    let status = match terminate_after_authority_loss(process, event) {
                        Ok(Some(status)) => status,
                        Ok(None) => {
                            return Err(quarantine_unconfirmed_termination(
                                coordinator,
                                grant,
                                format!(
                                    "leader did not exit within the bounded {}ms TERM and {}ms KILL waits",
                                    AUTHORITY_LOSS_TERM_GRACE.as_millis(),
                                    AUTHORITY_LOSS_KILL_GRACE.as_millis()
                                ),
                                event,
                                observe_phase,
                            ));
                        }
                        Err(source) => {
                            return Err(quarantine_unconfirmed_termination(
                                coordinator,
                                grant,
                                format!("failed to observe child exit: {source}"),
                                event,
                                observe_phase,
                            ));
                        }
                    };
                    return Ok(process_completion(process, status));
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
