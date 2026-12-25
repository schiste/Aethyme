//! Stopping the child and the cleanup watcher.

use super::*;

/// Stop only an unreaped child owned by this process, with a bounded reap poll.
/// Whole-group cleanup belongs to the still-live watcher after supervisor exit.
#[cfg(unix)]
pub(super) fn stop_direct_child(child: &mut std::process::Child) {
    use std::time::{Duration, Instant};
    match child.try_wait() {
        Ok(Some(_)) => return,
        Err(error) => {
            crate::warn_unrecorded("inspect owned child before stop", Err::<(), _>(error));
            return;
        }
        Ok(None) => {}
    }
    crate::warn_unrecorded("stop unreaped agent child", child.kill());
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Err(error) => {
                crate::warn_unrecorded("poll owned child reap", Err::<(), _>(error));
                return;
            }
            Ok(None) if Instant::now() >= deadline => {
                crate::warn_unrecorded(
                    "owned child reap remains incomplete",
                    Err::<(), _>(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "child did not reap before cleanup deadline",
                    )),
                );
                return;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

#[cfg(unix)]
pub(super) fn cleanup_watcher(expected: &str) -> io::Result<u8> {
    use std::io::Write as _;
    let parent: i32 = expected.parse().map_err(io::Error::other)?;
    // SAFETY: these kernel identity queries take no arguments or pointers.
    let (actual_parent, group, pid) = unsafe { (libc::getppid(), libc::getpgrp(), libc::getpid()) };
    if parent <= 1 || actual_parent != parent || group != parent || pid == parent {
        return Err(io::Error::other("cleanup watcher ownership mismatch"));
    }
    let mut ready = io::stdout().lock();
    writeln!(ready, "AETHYME_AGENT_READY cleanup-{parent}")?;
    ready.flush()?;
    drop(ready);
    // SAFETY: getppid is a read-only kernel identity query without arguments.
    while unsafe { libc::getppid() } == parent {
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    #[cfg(test)]
    if let Some(path) = std::env::var_os("AETHYME_TEST_AGENT_CLEANUP_HOLD") {
        let path = std::path::PathBuf::from(path);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while path.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    // This still-live member pins the original PGID after the supervisor dies.
    // It kills itself with any remaining ordinary descendants, so no later
    // signal can accidentally target a recycled process-group id.
    // SAFETY: getpgrp is a read-only kernel identity query without arguments.
    if unsafe { libc::getpgrp() } != parent {
        return Err(io::Error::other("cleanup watcher group changed"));
    }
    // SAFETY: this still-live watcher belongs to and pins the verified group;
    // SIGKILL includes itself, so no signal can follow group-id reuse.
    if unsafe { libc::killpg(parent, libc::SIGKILL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(125) // SIGKILL includes this watcher; reaching here is nonconclusive.
}

#[cfg(unix)]
pub(crate) fn start_cleanup_watcher_for_inline() -> io::Result<std::process::Child> {
    start_cleanup_watcher()
}

#[cfg(unix)]
pub(super) fn start_cleanup_watcher() -> io::Result<std::process::Child> {
    use std::process::{Command, Stdio};
    let parent = std::process::id();
    let mut process = Command::new(std::env::current_exe()?);
    #[cfg(not(test))]
    process.arg(CLEANUP_FLAG).arg(parent.to_string());
    #[cfg(test)]
    process
        .args([
            "--exact",
            "agent_supervisor::tests::cleanup_child_fixture",
            "--nocapture",
            "--quiet",
        ])
        .env("AETHYME_TEST_AGENT_CLEANUP_PARENT", parent.to_string());
    // Deliberately inherit the supervisor group, not process_group(0).
    let mut child = crate::bounded_output::spawn_serialized(
        process
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )?;
    let readiness = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing cleanup readiness pipe"))
        .and_then(|mut stdout| await_ready(&mut stdout, &format!("cleanup-{parent}")));
    if let Err(error) = readiness {
        stop_direct_child(&mut child);
        return Err(error);
    }
    Ok(child)
}
