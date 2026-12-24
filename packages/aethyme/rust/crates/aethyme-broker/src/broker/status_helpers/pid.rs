//! Whether the process of a session is alive.

use super::*;

/// Spawned agents own a process group whose id is their stored supervisor PID.
/// Keep the session protected through detached descendant cleanup, including
/// the interval after the supervisor is reaped. Legacy plain PIDs still use
/// the ordinary process check first. An ambiguous group probe protects data.
pub(crate) fn session_pid_alive(pid: i64) -> bool {
    if pid <= 0 || i32::try_from(pid).is_err() {
        return true; // Corrupt session ownership is unknown, never cleanup authority.
    }
    if pid_alive(pid) {
        return true;
    }
    #[cfg(unix)]
    {
        // SAFETY: the validated positive process-group id is only probed with
        // signal zero, which delivers no signal or mutates another process.
        if unsafe { libc::killpg(pid as i32, 0) } == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
    #[cfg(not(unix))]
    false
}

/// True when the PID exists and is not a zombie (macOS/Linux — the v0
/// platforms). `kill -0` alone is wrong here: it succeeds on zombies,
/// and an exited-but-unreaped agent must read as dead.
///
/// Asks the kernel directly where the platform allows it -- `/proc/<pid>/stat`
/// on Linux, `proc_pidinfo` on macOS -- so the common case forks nothing. `ps`
/// is only the fallback for an answer the kernel refused to give (for example
/// another user's process). The distinction matters at fleet scale: `broker
/// status` is every session's first command and calls this once per live
/// session, so a 40-session status forked 40 `ps` processes. The repository's
/// own measurements put a 19-session `status` at 2m54s of wall time.
pub(crate) fn pid_alive(pid: i64) -> bool {
    // PID 0 is the kernel (`kernel_task` on macOS) and negative values name
    // process groups; neither is ever an agent. Answering here also keeps an
    // invalid PID off the `ps` fallback: an unprivileged `proc_pidinfo(0)` is
    // refused with EPERM rather than ESRCH, which would otherwise cost a fork.
    if pid <= 0 || i32::try_from(pid).is_err() {
        return false;
    }
    if let Some(alive) = kernel_pid_alive(pid) {
        return alive;
    }
    match Command::new(crate::system_programs::ps())
        .args(["-o", "state=", "-p", &pid.to_string()])
        .stderr(Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => {
            let state = String::from_utf8_lossy(&output.stdout).trim().to_string();
            !state.is_empty() && !state.starts_with('Z')
        }
        _ => false,
    }
}
