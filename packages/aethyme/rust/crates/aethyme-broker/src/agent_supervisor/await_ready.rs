//! Waiting for the agent to be ready.

use super::*;

#[cfg(unix)]
pub(crate) fn await_ready(stdout: &mut std::process::ChildStdout, nonce: &str) -> io::Result<()> {
    crate::gates::bounded_log::set_nonblocking(stdout)?;
    let _span = crate::phase_telemetry::span("agent_supervisor_readiness");
    let expected = format!("AETHYME_AGENT_READY {nonce}");
    // The supervisor verifies the repository and starts its cleanup watcher
    // before announcing readiness; allow slow hosts to complete that work.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let progress = format!("AETHYME_AGENT_VALIDATED {nonce}");
    await_ready_with_progress(
        stdout,
        &expected,
        deadline,
        Some((&progress, std::time::Duration::from_secs(30))),
        || {
            std::thread::sleep(std::time::Duration::from_millis(5));
        },
    )
}

#[cfg(all(unix, test))]
pub(super) fn await_ready_with_wait<R: std::io::Read>(
    stdout: &mut R,
    expected: &str,
    deadline: std::time::Instant,
    wait: impl FnMut(),
) -> io::Result<()> {
    await_ready_with_progress(stdout, expected, deadline, None, wait)
}

#[cfg(unix)]
fn await_ready_with_progress<R: std::io::Read>(
    stdout: &mut R,
    expected: &str,
    deadline: std::time::Instant,
    progress: Option<(&str, std::time::Duration)>,
    wait: impl FnMut(),
) -> io::Result<()> {
    await_ready_with_clock(
        stdout,
        expected,
        deadline,
        progress,
        wait,
        std::time::Instant::now,
    )
}

#[cfg(not(unix))]
pub(crate) fn await_ready(_: &mut std::process::ChildStdout, _: &str) -> io::Result<()> {
    ensure_supported()
}
