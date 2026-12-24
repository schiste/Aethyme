//! The readiness wait against a clock.

use super::*;

#[cfg(unix)]
pub(super) fn await_ready_with_clock<R: std::io::Read>(
    stdout: &mut R,
    expected: &str,
    mut deadline: std::time::Instant,
    mut progress: Option<(&str, std::time::Duration)>,
    mut wait: impl FnMut(),
    mut now: impl FnMut() -> std::time::Instant,
) -> io::Result<()> {
    let mut phase = Some(crate::phase_telemetry::span(
        "agent_supervisor_initial_readiness",
    ));
    let mut line = Vec::new();
    let mut total = 0;
    loop {
        let mut byte = [0u8];
        match stdout.read(&mut byte) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "agent supervisor closed before readiness",
                ));
            }
            Ok(_) => {
                total += 1;
                if total > 4096 {
                    return Err(io::Error::other("oversized supervisor readiness response"));
                }
                if byte[0] == b'\n' {
                    if line == expected.as_bytes() {
                        if now() >= deadline {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "agent supervisor readiness timed out",
                            ));
                        }
                        return Ok(());
                    }
                    if let Some((frame, allowance)) = progress
                        && line == frame.as_bytes()
                    {
                        if now() >= deadline {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "agent supervisor readiness timed out",
                            ));
                        }
                        drop(phase.take());
                        phase = Some(crate::phase_telemetry::span(
                            "agent_supervisor_cleanup_readiness",
                        ));
                        deadline = now() + allowance;
                        progress = None;
                        line.clear();
                        continue;
                    }
                    #[cfg(not(test))]
                    return Err(io::Error::other("invalid supervisor readiness response"));
                    #[cfg(test)]
                    line.clear(); // Rust's test harness emits a bounded preamble.
                } else {
                    line.push(byte[0]);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "agent supervisor readiness timed out",
                    ));
                }
                wait();
                continue;
            }
            Err(error) => return Err(error),
        }
        if now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "agent supervisor readiness timed out",
            ));
        }
    }
}
