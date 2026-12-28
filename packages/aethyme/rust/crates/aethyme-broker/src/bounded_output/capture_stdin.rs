//! Capturing with input.

use super::*;

pub(super) fn capture_with_stdin(
    command: &mut Command,
    input: Stdio,
    budget: Duration,
    max_stream_bytes: usize,
) -> io::Result<LimitedOutput> {
    let _span = crate::phase_telemetry::subprocess_span(command);
    checked_deadline(budget)?;
    checked_stream_limit(max_stream_bytes)?;
    if budget.is_zero() {
        return Ok(LimitedOutput::Deadline);
    }

    let mut child = LimitedChild(spawn_serialized(
        command
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?);
    let mut stdout_reader = child
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let mut stderr_reader = child
        .0
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("missing stderr"))?;
    set_probe_nonblocking(&stdout_reader)?;
    set_probe_nonblocking(&stderr_reader)?;
    // The budget is the child's: a wait for the spawn lock is not charged
    // to it, so a busy lock cannot time a `ps` snapshot out.
    let deadline = checked_deadline(budget)?;

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut stdout_closed = false;
    let mut stderr_closed = false;
    let mut waiting = ExitWait::default();
    let mut status = None;
    loop {
        if Instant::now() >= deadline {
            return Ok(LimitedOutput::Deadline);
        }

        if !stdout_closed {
            stdout_closed = matches!(
                read_probe_stream(&mut stdout_reader, &mut stdout, max_stream_bytes, deadline)?,
                ProbeStreamRead::Closed
            );
            if stdout.len() > max_stream_bytes {
                return Ok(LimitedOutput::OutputLimit);
            }
        }
        if !stderr_closed {
            stderr_closed = matches!(
                read_probe_stream(&mut stderr_reader, &mut stderr, max_stream_bytes, deadline)?,
                ProbeStreamRead::Closed
            );
            if stderr.len() > max_stream_bytes {
                return Ok(LimitedOutput::OutputLimit);
            }
        }
        if status.is_none() {
            status = child.0.try_wait()?;
        }
        if stdout_closed
            && stderr_closed
            && let Some(status) = status.as_ref()
        {
            if Instant::now() >= deadline {
                return Ok(LimitedOutput::Deadline);
            }
            return Ok(LimitedOutput::Completed(Output {
                status: *status,
                stdout,
                stderr,
            }));
        }
        waiting.wait_for_output(
            &[
                (!stdout_closed).then_some(&stdout_reader as &dyn OutputPipe),
                (!stderr_closed).then_some(&stderr_reader as &dyn OutputPipe),
            ],
            OUTPUT_WAIT,
            deadline,
        );
    }
}
