//! A bounded pipeline of two commands.

use super::*;

/// Run two children as a streaming pipeline with finite stdin for the first
/// child and bounded output capture from both children. The first child's
/// stdout remains a pipe into the second; patch data is never buffered here.
pub(crate) fn pipeline_with_input_limited(
    first: &mut Command,
    input: File,
    second: &mut Command,
    budget: Duration,
    max_stream_bytes: usize,
) -> io::Result<LimitedPipelineOutput> {
    let _span = crate::phase_telemetry::subprocess_span(first);
    let deadline = checked_deadline(budget)?;
    checked_stream_limit(max_stream_bytes)?;
    if Instant::now() >= deadline {
        return Ok(LimitedPipelineOutput::Deadline);
    }

    let mut first = LimitedChild(
        first
            .stdin(Stdio::from(input))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let first_stdout = first
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing first-child stdout"))?;
    let mut first_stderr = first
        .0
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("missing first-child stderr"))?;
    let (mut first, mut second) = spawn_pipeline_second(first, first_stdout, second)?;
    let mut second_stdout = second
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing second-child stdout"))?;
    let mut second_stderr = second
        .0
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("missing second-child stderr"))?;
    set_probe_nonblocking(&first_stderr)?;
    set_probe_nonblocking(&second_stdout)?;
    set_probe_nonblocking(&second_stderr)?;

    let mut first_stderr_bytes = Vec::new();
    let mut second_stdout_bytes = Vec::new();
    let mut second_stderr_bytes = Vec::new();
    let mut first_stderr_closed = false;
    let mut second_stdout_closed = false;
    let mut second_stderr_closed = false;
    let mut waiting = ExitWait::default();
    let mut first_status = None;
    let mut second_status = None;
    loop {
        if Instant::now() >= deadline {
            return Ok(LimitedPipelineOutput::Deadline);
        }

        if !first_stderr_closed {
            first_stderr_closed = matches!(
                read_probe_stream(
                    &mut first_stderr,
                    &mut first_stderr_bytes,
                    max_stream_bytes,
                    deadline,
                )?,
                ProbeStreamRead::Closed
            );
            if first_stderr_bytes.len() > max_stream_bytes {
                return Ok(LimitedPipelineOutput::OutputLimit);
            }
        }
        if !second_stdout_closed {
            second_stdout_closed = matches!(
                read_probe_stream(
                    &mut second_stdout,
                    &mut second_stdout_bytes,
                    max_stream_bytes,
                    deadline
                )?,
                ProbeStreamRead::Closed
            );
            if second_stdout_bytes.len() > max_stream_bytes {
                return Ok(LimitedPipelineOutput::OutputLimit);
            }
        }
        if !second_stderr_closed {
            second_stderr_closed = matches!(
                read_probe_stream(
                    &mut second_stderr,
                    &mut second_stderr_bytes,
                    max_stream_bytes,
                    deadline
                )?,
                ProbeStreamRead::Closed
            );
            if second_stderr_bytes.len() > max_stream_bytes {
                return Ok(LimitedPipelineOutput::OutputLimit);
            }
        }
        if first_status.is_none() {
            first_status = first.0.try_wait()?;
        }
        if second_status.is_none() {
            second_status = second.0.try_wait()?;
        }
        if first_stderr_closed
            && second_stdout_closed
            && second_stderr_closed
            && let (Some(first_status), Some(second_status)) =
                (first_status.as_ref(), second_status.as_ref())
        {
            if Instant::now() >= deadline {
                return Ok(LimitedPipelineOutput::Deadline);
            }
            return Ok(LimitedPipelineOutput::Completed {
                first_status: *first_status,
                first_stderr: first_stderr_bytes,
                second: Output {
                    status: *second_status,
                    stdout: second_stdout_bytes,
                    stderr: second_stderr_bytes,
                },
            });
        }
        waiting.wait_for_output(
            &[
                (!first_stderr_closed).then_some(&first_stderr as &dyn OutputPipe),
                (!second_stdout_closed).then_some(&second_stdout as &dyn OutputPipe),
                (!second_stderr_closed).then_some(&second_stderr as &dyn OutputPipe),
            ],
            OUTPUT_WAIT,
            deadline,
        );
    }
}

pub(super) fn spawn_pipeline_second(
    first: LimitedChild,
    first_stdout: std::process::ChildStdout,
    second: &mut Command,
) -> io::Result<(LimitedChild, LimitedChild)> {
    let second = LimitedChild(
        second
            .stdin(Stdio::from(first_stdout))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    Ok((first, second))
}

#[derive(Debug)]
pub(crate) enum LimitedPipelineOutput {
    Completed {
        first_status: ExitStatus,
        first_stderr: Vec<u8>,
        second: Output,
    },
    Deadline,
    OutputLimit,
}
