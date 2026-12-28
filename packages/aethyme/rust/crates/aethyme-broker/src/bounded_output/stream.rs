//! Streaming stdout to a writer.

use super::*;

/// Stream stdout into `writer` while independently bounding stderr, the
/// process-group lifetime and the bytes written to the sink. Deadline checks
/// surround pipe reads and sink writes; a sink blocked in the operating system
/// can still outlive the deadline while that write is in progress.
#[cfg(unix)]
pub(crate) fn stream_stdout_to_writer_limited_in_owned_group<W: Write>(
    command: &mut Command,
    budget: Duration,
    max_stdout_bytes: u64,
    max_stderr_bytes: usize,
    writer: &mut W,
) -> io::Result<LimitedStreamOutput> {
    let _span = crate::phase_telemetry::subprocess_span(command);
    let started = Instant::now();
    let deadline = started
        .checked_add(budget)
        .ok_or_else(|| io::Error::other("process deadline overflow"))?;
    max_stdout_bytes
        .checked_add(1)
        .ok_or_else(|| io::Error::other("process stdout limit overflow"))?;
    max_stderr_bytes
        .checked_add(1)
        .ok_or_else(|| io::Error::other("process stderr limit overflow"))?;
    if Instant::now() >= deadline {
        return Ok(LimitedStreamOutput::Deadline);
    }

    let child = spawn_in_owned_group(command)?;
    let process_group = child.id() as i32;
    let mut child = OwnedProbeChild::new(child, process_group);
    let mut stdout_reader = child
        .child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let mut stderr_reader = child
        .child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("missing stderr"))?;
    set_probe_nonblocking(&stdout_reader)?;
    set_probe_nonblocking(&stderr_reader)?;

    let mut stdout_bytes = 0_u64;
    let mut stderr = Vec::new();
    let mut stdout_closed = false;
    let mut stderr_closed = false;
    let mut waiting = ExitWait::default();
    loop {
        if Instant::now() >= deadline {
            child.terminate_and_reap()?;
            return Ok(LimitedStreamOutput::Deadline);
        }

        if !stdout_closed {
            match write_probe_stream(
                &mut stdout_reader,
                writer,
                &mut stdout_bytes,
                max_stdout_bytes,
                deadline,
            )? {
                WriteProbeStreamRead::Open => {}
                WriteProbeStreamRead::Closed => stdout_closed = true,
                WriteProbeStreamRead::OutputLimit => {
                    child.terminate_and_reap()?;
                    return Ok(LimitedStreamOutput::StdoutLimit);
                }
            }
        }
        if !stderr_closed {
            stderr_closed = matches!(
                read_probe_stream(&mut stderr_reader, &mut stderr, max_stderr_bytes, deadline)?,
                ProbeStreamRead::Closed
            );
            if stderr.len() > max_stderr_bytes {
                child.terminate_and_reap()?;
                return Ok(LimitedStreamOutput::StderrLimit);
            }
        }

        if child.leader_exited_without_reaping()? {
            // Reap the leader, then stop the group only if members remain:
            // while any member lives the group id cannot be reused.
            let status = child.reap_exited_leader_and_settle_group()?;
            let drain_deadline = Instant::now()
                .checked_add(Duration::from_millis(250))
                .ok_or_else(|| io::Error::other("pipe drain deadline overflow"))?;
            while !stdout_closed || !stderr_closed {
                if !stdout_closed {
                    match write_probe_stream(
                        &mut stdout_reader,
                        writer,
                        &mut stdout_bytes,
                        max_stdout_bytes,
                        drain_deadline,
                    )? {
                        WriteProbeStreamRead::Open => {}
                        WriteProbeStreamRead::Closed => stdout_closed = true,
                        WriteProbeStreamRead::OutputLimit => {
                            return Ok(LimitedStreamOutput::StdoutLimit);
                        }
                    }
                }
                if !stderr_closed {
                    stderr_closed = matches!(
                        read_probe_stream(
                            &mut stderr_reader,
                            &mut stderr,
                            max_stderr_bytes,
                            drain_deadline,
                        )?,
                        ProbeStreamRead::Closed
                    );
                }
                if stderr.len() > max_stderr_bytes {
                    return Ok(LimitedStreamOutput::StderrLimit);
                }
                if stdout_closed && stderr_closed {
                    if Instant::now() >= deadline {
                        return Ok(LimitedStreamOutput::Deadline);
                    }
                    return Ok(LimitedStreamOutput::Completed {
                        status,
                        stdout_bytes,
                        stderr,
                    });
                }
                if Instant::now() >= drain_deadline {
                    return Err(io::Error::other(
                        "child output remained open after owned-group cleanup",
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if Instant::now() >= deadline {
                return Ok(LimitedStreamOutput::Deadline);
            }
            return Ok(LimitedStreamOutput::Completed {
                status,
                stdout_bytes,
                stderr,
            });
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

#[cfg(not(unix))]
pub(crate) fn stream_stdout_to_writer_limited_in_owned_group<W: Write>(
    _command: &mut Command,
    _budget: Duration,
    _max_stdout_bytes: u64,
    _max_stderr_bytes: usize,
    _writer: &mut W,
) -> io::Result<LimitedStreamOutput> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "owned process-group streaming is unavailable on this platform",
    ))
}
