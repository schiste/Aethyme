//! The client side of the daemon socket.

use super::*;

pub(super) fn probe_version_banner(
    path: &Path,
    program: &str,
    expected_identity: &str,
    budget: &RuntimeValidationBudget,
) -> Result<bool, String> {
    let timeout = budget.remaining_time()?.min(VERSION_PROBE_BUDGET);
    let output = bounded_version_output(path, timeout)?;
    Ok(output.status.success()
        && version_banner_matches(
            &String::from_utf8_lossy(&output.stdout),
            program,
            expected_identity,
        ))
}

pub(super) fn bounded_version_output(
    path: &Path,
    timeout: Duration,
) -> Result<VersionOutput, String> {
    let child = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove(RUNTIME_PIN_STDIN_ENV)
        .env_remove(RUNTIME_PIN_PATH_ENV)
        .spawn()
        .map_err(|error| format!("run {} --version: {error}", path.display()))?;
    let mut child = VersionProbeChild {
        child,
        reaped: false,
    };
    let stdout = child
        .child
        .stdout
        .take()
        .ok_or_else(|| "managed runtime version probe has no stdout".to_string())?;
    let (sender, receiver) = mpsc::channel::<std::io::Result<Vec<u8>>>();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take((VERSION_PROBE_BYTES + 1) as u64)
            .read_to_end(&mut bytes);
        let _ = sender.send(result.map(|_| bytes));
    });

    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| "managed runtime version deadline overflow".to_string())?;
    let mut status = None;
    let mut output: Option<Vec<u8>> = None;
    loop {
        if Instant::now() >= deadline {
            return Err("managed runtime version probe exceeded its time budget".into());
        }
        if status.is_none() {
            status = child.child.try_wait().map_err(|error| error.to_string())?;
            child.reaped = status.is_some();
        }
        if status.is_some() && output.is_some() {
            let status = status.take().expect("child status was checked above");
            let output = output.take().expect("probe output was checked above");
            if output.len() > VERSION_PROBE_BYTES {
                return Err("managed runtime version probe exceeded its output budget".into());
            }
            return Ok(VersionOutput {
                status,
                stdout: output,
            });
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if output.is_none() {
            match receiver.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(result) => {
                    output = Some(result.map_err(|error| error.to_string())?);
                    if output
                        .as_ref()
                        .is_some_and(|bytes| bytes.len() > VERSION_PROBE_BYTES)
                    {
                        return Err(
                            "managed runtime version probe exceeded its output budget".into()
                        );
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("managed runtime version output reader disconnected".into());
                }
            }
        } else {
            // The reader sends as soon as stdout reaches EOF, which can happen
            // before a child that closed stdout exits. Once output is collected,
            // keep polling the child under the same deadline without treating
            // the reader thread's normal sender drop as a disconnection error.
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }
}

impl Drop for VersionProbeChild {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
