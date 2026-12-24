//! Running a command with bounded output.

use super::*;

/// A finite process observation. Limits apply independently to both streams.
#[derive(Debug)]
pub(crate) enum LimitedOutput {
    Completed(Output),
    Deadline,
    OutputLimit,
}

/// Stream a child's stdout to a caller-owned sink without retaining the
/// payload in memory. The byte probe past each cap is never written.
#[derive(Debug)]
pub(crate) enum LimitedStreamOutput {
    Completed {
        status: ExitStatus,
        stdout_bytes: u64,
        stderr: Vec<u8>,
    },
    Deadline,
    StdoutLimit,
    StderrLimit,
}

/// Bound memory and elapsed time even if a descendant holds a pipe open.
/// Only this invocation's direct child is killed; no process-name matching.
pub(crate) fn output_limited(
    command: &mut Command,
    budget: Duration,
    max_stream_bytes: usize,
) -> io::Result<LimitedOutput> {
    #[cfg(any(unix, windows))]
    {
        capture_with_stdin(command, Stdio::null(), budget, max_stream_bytes)
    }
    #[cfg(not(any(unix, windows)))]
    {
        output_limited_fallback(command, budget, max_stream_bytes)
    }
}

// Preserve the existing implementation on targets without a nonblocking pipe
// probe. Supported Unix/Windows paths own their pipe handles in the caller and
// leave no detached output readers after cancellation.
#[cfg(not(any(unix, windows)))]
fn output_limited_fallback(
    command: &mut Command,
    budget: Duration,
    max_stream_bytes: usize,
) -> io::Result<LimitedOutput> {
    let started = Instant::now();
    let deadline = started
        .checked_add(budget)
        .ok_or_else(|| io::Error::other("process deadline overflow"))?;
    let cap = max_stream_bytes
        .checked_add(1)
        .and_then(|value| u64::try_from(value).ok())
        .ok_or_else(|| io::Error::other("process output limit overflow"))?;
    if Instant::now() >= deadline {
        return Ok(LimitedOutput::Deadline);
    }
    let mut child = LimitedChild(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let stdout = child
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let stderr = child
        .0
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("missing stderr"))?;
    let (sender, receiver) = mpsc::channel();
    for (is_stdout, stream) in [
        (true, Box::new(stdout) as Box<dyn Read + Send>),
        (false, Box::new(stderr) as Box<dyn Read + Send>),
    ] {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = stream.take(cap).read_to_end(&mut bytes).map(|_| bytes);
            // The receiver can disappear when the invocation expires.
            crate::warn_unrecorded(
                "deliver bounded process output",
                sender.send((is_stdout, result)),
            );
        });
    }
    drop(sender);
    let mut stdout = None;
    let mut stderr = None;
    let mut status = None;
    loop {
        // A cached exit must never turn an expired observation into success.
        if Instant::now() >= deadline {
            return Ok(LimitedOutput::Deadline);
        }
        if status.is_none() {
            status = child.0.try_wait()?;
        }
        if let (Some(status), Some(stdout), Some(stderr)) =
            (status, stdout.as_mut(), stderr.as_mut())
        {
            if Instant::now() >= deadline {
                return Ok(LimitedOutput::Deadline);
            }
            return Ok(LimitedOutput::Completed(Output {
                status,
                stdout: std::mem::take(stdout),
                stderr: std::mem::take(stderr),
            }));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(remaining.min(Duration::from_millis(10))) {
            Ok((is_stdout, result)) => {
                let bytes = result?;
                if bytes.len() > max_stream_bytes {
                    return Ok(LimitedOutput::OutputLimit);
                }
                if is_stdout {
                    stdout = Some(bytes);
                } else {
                    stderr = Some(bytes);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if stdout.is_none() || stderr.is_none() {
                    return Err(io::Error::other("process output reader disconnected"));
                }
                std::thread::sleep(remaining.min(Duration::from_millis(1)));
            }
        }
    }
}

/// Run one child with a finite file-backed stdin and bounded captured output.
///
/// Like the null-input capture on Unix/Windows, this polls owned pipe handles
/// directly. A descendant holding a pipe cannot leave a detached output reader
/// blocked after the deadline.
pub(crate) fn output_with_input_limited(
    command: &mut Command,
    input: File,
    budget: Duration,
    max_stream_bytes: usize,
) -> io::Result<LimitedOutput> {
    capture_with_stdin(command, Stdio::from(input), budget, max_stream_bytes)
}
