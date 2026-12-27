//! Process group and version of a worker about to start.

use super::*;

/// Keep cache-only continuation outside the launching broker's owned process
/// group. Agent and inline supervisors tear down their group after the launcher
/// exits; the worker's durable request/cursor make this independent lifetime
/// recoverable without leaving it attached to that cleanup.
#[cfg(unix)]
pub(in super::super) fn configure_artifact_worker_process_group(command: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    command.process_group(0);
}

#[cfg(not(unix))]
pub(in super::super) fn configure_artifact_worker_process_group(_: &mut Command) {
    // This continuation remains best-effort on platforms without Unix groups.
}

pub(in super::super) fn worker_binary_version(binary: &Path) -> Option<String> {
    let mut child = Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                crate::warn_unrecorded(
                    "stop timed-out artifact worker version probe",
                    child.kill(),
                );
                crate::warn_unrecorded(
                    "reap timed-out artifact worker version probe",
                    child.wait(),
                );
                return None;
            }
            Err(error) => {
                crate::warn_unrecorded::<(), _>(
                    "inspect artifact worker version probe",
                    Err(error),
                );
                crate::warn_unrecorded("stop failed artifact worker version probe", child.kill());
                crate::warn_unrecorded("reap failed artifact worker version probe", child.wait());
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut stdout = Vec::new();
    child
        .stdout
        .take()?
        .take(4096)
        .read_to_end(&mut stdout)
        .ok()?;
    String::from_utf8(stdout)
        .ok()?
        .lines()
        .next()
        .map(str::to_string)
}
