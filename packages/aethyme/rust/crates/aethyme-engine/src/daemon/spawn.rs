//! The client side of the daemon socket.

use super::*;

/// Spawn a detached daemon and, when managed, transfer the exact bundle pin
/// through stdin. The daemon takes ownership before the launcher releases its
/// copy, so updater pruning never sees a pin gap.
pub(super) fn clear_runtime_pin_handoff_environment(command: &mut Command) {
    command.env_remove(RUNTIME_PIN_STDIN_ENV);
    command.env_remove(RUNTIME_PIN_PATH_ENV);
}

pub fn start_detached_with_runtime_pin(
    repo: &Path,
    serve_exe: &Path,
    opts: &StartOptions,
    pin: Option<&RuntimeBundlePin>,
) -> Result<StartOutcome, String> {
    if let Some(pin) = pin
        && fs::canonicalize(serve_exe).ok().as_deref() != Some(pin.engine_path().as_path())
    {
        return Err("daemon executable does not match its runtime bundle pin".into());
    }
    let pidfile = pidfile_path_for(repo);
    if pidfile.exists() {
        if let Ok(pid_str) = std::fs::read_to_string(&pidfile)
            && let Ok(pid) = pid_str.trim().parse::<i32>()
        {
            // SAFETY: `kill` with signal 0 performs the existence and
            // permission check without delivering a signal, and it takes the
            // pid by value. It dereferences no pointer this crate owns, so
            // `pid` only has to be a valid i32, which `parse` just produced.
            let alive = unsafe { libc::kill(pid, 0) };
            if alive == 0 {
                return Ok(StartOutcome::AlreadyRunning(pid));
            }
        }
        let _ = std::fs::remove_file(&pidfile);
    }

    let aethyme_dir = repo.join(".aethyme");
    std::fs::create_dir_all(&aethyme_dir).map_err(|e| format!("create .aethyme: {e}"))?;

    let log_path = logfile_path_for(repo);
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| format!("open logfile {}: {}", log_path.display(), e))?;
    let log_stdout = log_file
        .try_clone()
        .map_err(|e| format!("clone log fd: {e}"))?;
    let log_stderr = log_file
        .try_clone()
        .map_err(|e| format!("clone log fd: {e}"))?;

    let mut cmd = std::process::Command::new(serve_exe);
    clear_runtime_pin_handoff_environment(&mut cmd);
    cmd.arg("daemon").arg("serve").arg("--repo").arg(repo);
    if let Some(idle) = &opts.idle_timeout {
        cmd.arg("--idle-timeout").arg(idle);
    }
    if let Some(pin) = pin {
        let pin_file = pin
            .file()
            .try_clone()
            .map_err(|error| format!("clone runtime pin for daemon child: {error}"))?;
        cmd.stdin(std::process::Stdio::from(pin_file))
            .env(RUNTIME_PIN_STDIN_ENV, "1")
            .env(RUNTIME_PIN_PATH_ENV, pin.pin_path());
    } else {
        cmd.stdin(std::process::Stdio::null());
    }
    cmd.stdout(std::process::Stdio::from(log_stdout))
        .stderr(std::process::Stdio::from(log_stderr));

    use std::os::unix::process::CommandExt;
    // SAFETY: `pre_exec` is documented as safe to call with a closure that is
    // async-signal-safe, and this one only calls `setsid` and converts errno
    // into an `io::Error` — no allocation, no locking, no Rust destructors
    // running between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn().map_err(|e| format!("spawn: {e}"))?;
    let pid = child.id();
    if let Err(error) = std::fs::write(&pidfile, pid.to_string()) {
        // Nothing else records this server, so `daemon stop` could not find
        // it: stop it here. Both calls fail only if it already ended.
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("write pidfile: {error} (stopped daemon {pid})"));
    }
    Ok(StartOutcome::Spawned(child))
}
