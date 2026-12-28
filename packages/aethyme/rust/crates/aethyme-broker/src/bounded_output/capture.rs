//! The capture loop of an owned group.

use super::*;

#[cfg(unix)]
pub(super) fn owned_group_capture(
    command: &mut Command,
    budget: Duration,
    max_stream_bytes: usize,
    stop: &mut dyn FnMut() -> bool,
    matched: &mut dyn FnMut(&[u8]) -> bool,
    partial: &mut PartialOutput,
) -> io::Result<OwnedGroupEnd> {
    let _span = crate::phase_telemetry::subprocess_span(command);
    let started = Instant::now();
    let deadline = started
        .checked_add(budget)
        .ok_or_else(|| io::Error::other("process deadline overflow"))?;
    max_stream_bytes
        .checked_add(1)
        .ok_or_else(|| io::Error::other("process output limit overflow"))?;
    if Instant::now() >= deadline {
        return Ok(OwnedGroupEnd::Output(LimitedOutput::Deadline));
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
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut stdout_closed = false;
    let mut stderr_closed = false;
    let mut waiting = ExitWait::default();
    let mut last_stop_check = Instant::now();
    loop {
        if Instant::now() >= deadline {
            partial.stdout = std::mem::take(&mut stdout);
            partial.stderr = std::mem::take(&mut stderr);
            child.terminate_and_reap()?;
            return Ok(OwnedGroupEnd::Output(LimitedOutput::Deadline));
        }
        if last_stop_check.elapsed() >= Duration::from_secs(1) {
            last_stop_check = Instant::now();
            if stop() {
                partial.stdout = std::mem::take(&mut stdout);
                partial.stderr = std::mem::take(&mut stderr);
                child.terminate_and_reap()?;
                return Ok(OwnedGroupEnd::Stopped);
            }
        }

        if !stdout_closed {
            let before = stdout.len();
            stdout_closed = matches!(
                read_probe_stream(&mut stdout_reader, &mut stdout, max_stream_bytes, deadline)?,
                ProbeStreamRead::Closed
            );
            if stdout.len() > max_stream_bytes {
                child.terminate_and_reap()?;
                return Ok(OwnedGroupEnd::Output(LimitedOutput::OutputLimit));
            }
            if stdout.len() > before && matched(&stdout) {
                child.terminate_and_reap()?;
                return Ok(OwnedGroupEnd::Matched(stdout));
            }
        }
        if !stderr_closed {
            stderr_closed = matches!(
                read_probe_stream(&mut stderr_reader, &mut stderr, max_stream_bytes, deadline)?,
                ProbeStreamRead::Closed
            );
            if stderr.len() > max_stream_bytes {
                child.terminate_and_reap()?;
                return Ok(OwnedGroupEnd::Output(LimitedOutput::OutputLimit));
            }
        }

        if child.leader_exited_without_reaping()? {
            // Even when the pipes are closed, a cooperative grandchild may
            // still be doing work: reap the leader, and stop the group only
            // if members remain (they keep its id reserved).
            let status = child.reap_exited_leader_and_settle_group()?;
            let drain_deadline = Instant::now() + Duration::from_millis(250);
            while !stdout_closed || !stderr_closed {
                if !stdout_closed {
                    stdout_closed = matches!(
                        read_probe_stream(
                            &mut stdout_reader,
                            &mut stdout,
                            max_stream_bytes,
                            drain_deadline,
                        )?,
                        ProbeStreamRead::Closed
                    );
                }
                if !stderr_closed {
                    stderr_closed = matches!(
                        read_probe_stream(
                            &mut stderr_reader,
                            &mut stderr,
                            max_stream_bytes,
                            drain_deadline,
                        )?,
                        ProbeStreamRead::Closed
                    );
                }
                if stdout.len() > max_stream_bytes || stderr.len() > max_stream_bytes {
                    return Ok(OwnedGroupEnd::Output(LimitedOutput::OutputLimit));
                }
                if stdout_closed && stderr_closed {
                    break;
                }
                if Instant::now() >= drain_deadline {
                    return Err(io::Error::other(
                        "profile probe output remained open after owned-group cleanup",
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            return Ok(OwnedGroupEnd::Output(LimitedOutput::Completed(Output {
                status,
                stdout,
                stderr,
            })));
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
