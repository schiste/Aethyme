//! Collecting a probe's output.

use super::*;

/// Read the probe's output without a helper thread: the pipe is
/// non-blocking and polled until the probe exits and the pipe closes, both
/// within `timeout`; anything else kills the process group.
#[cfg(unix)]
pub(super) fn collect_probe_output(
    child: &mut std::process::Child,
    stdout: std::process::ChildStdout,
    timeout: std::time::Duration,
) -> Result<(Option<i32>, Vec<u8>), String> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    let fd = stdout.as_raw_fd();
    // SAFETY: `fd` is the open read end of the probe's stdout pipe, owned by
    // `stdout` for the whole function.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    let set = if flags < 0 {
        -1
    } else {
        // SAFETY: as above; F_SETFL only changes this descriptor's flags.
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) }
    };
    if set < 0 {
        kill_probe(child);
        return Err("the probe's output pipe could not be made non-blocking".into());
    }
    let mut stdout = stdout;
    let deadline = std::time::Instant::now() + timeout;
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8192];
    let mut status = None;
    let mut exited_at = None;
    loop {
        let mut closed = false;
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => {
                    closed = true;
                    break;
                }
                Ok(read) => {
                    output.extend_from_slice(&buffer[..read]);
                    if output.len() > RUNTIME_PROBE_MAX_OUTPUT {
                        kill_probe(child);
                        return Err("the probe printed more than 64 KiB".into());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    kill_probe(child);
                    return Err(format!("the probe's output could not be read: {error}"));
                }
            }
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(exit)) => {
                    status = Some(exit.code());
                    exited_at = Some(std::time::Instant::now());
                }
                Ok(None) => {}
                Err(error) => {
                    kill_probe(child);
                    return Err(format!("the probe could not be waited on: {error}"));
                }
            }
        }
        let now = std::time::Instant::now();
        match (status, closed) {
            (Some(code), true) => return Ok((code, output)),
            (Some(_), false)
                if exited_at.is_some_and(|at| now >= at + RUNTIME_PROBE_PIPE_GRACE) =>
            {
                kill_probe(child);
                return Err("a process left by the probe kept its output open".into());
            }
            _ if now >= deadline => {
                kill_probe(child);
                return Err(format!(
                    "the probe did not finish within {} ms",
                    timeout.as_millis()
                ));
            }
            _ => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
    }
}

#[cfg(not(unix))]
pub(super) fn collect_probe_output(
    child: &mut std::process::Child,
    mut stdout: std::process::ChildStdout,
    _timeout: std::time::Duration,
) -> Result<(Option<i32>, Vec<u8>), String> {
    use std::io::Read;
    let mut output = Vec::new();
    stdout
        .read_to_end(&mut output)
        .map_err(|error| format!("the probe's output could not be read: {error}"))?;
    let status = child
        .wait()
        .map_err(|error| format!("the probe could not be waited on: {error}"))?;
    Ok((status.code(), output))
}

/// Kill the probe's process group (Unix) and the probe, then reap it.
fn kill_probe(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        if let Ok(pid) = libc::pid_t::try_from(child.id()) {
            // SAFETY: kill(2) with a negative pid signals the probe's own
            // process group, created for it by `process_group(0)`.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
    if let Err(error) = child.kill()
        && error.kind() != io::ErrorKind::InvalidInput
    {
        eprintln!("warning: aethyme could not stop a runtime probe: {error}");
    }
    if let Err(error) = child.wait() {
        eprintln!("warning: aethyme could not reap a runtime probe: {error}");
    }
}
