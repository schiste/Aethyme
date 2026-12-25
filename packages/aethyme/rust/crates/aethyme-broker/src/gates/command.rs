//! Spawning and running a gate command.

use super::*;

pub(super) fn bounded_gate_diagnostic(mut message: String) -> String {
    const MAX_DIAGNOSTIC_BYTES: usize = 4 * 1024;
    if message.len() > MAX_DIAGNOSTIC_BYTES {
        let mut boundary = MAX_DIAGNOSTIC_BYTES;
        while !message.is_char_boundary(boundary) {
            boundary -= 1;
        }
        message.truncate(boundary);
        message.push_str("…[truncated]");
    }
    message
}

pub(super) fn spawn_gate_command(
    command: &mut std::process::Command,
    deadline: Option<Instant>,
) -> Result<std::process::Child, std::io::Error> {
    require_command_allowance(deadline)?;
    command.spawn()
}

pub(super) fn remove_gate_pidfile_after_setup_failure(pidfile: &Path, reason: &str) {
    match std::fs::remove_file(pidfile) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => crate::warn_unrecorded(reason, Err::<(), _>(error)),
    }
}

pub(super) fn run_gate_command(
    command: &str,
    context: GateCommandContext<'_>,
    artifact_use: &mut GateArtifactUseGuard,
) -> Result<GateCommandOutcome, std::io::Error> {
    // Unattended bulk deleters on this volume yield the disk while it runs.
    let _foreground_io = crate::foreground_io::ForegroundIoMark::enter("gate", context.cwd);
    run_gate_command_inner(command, &context, artifact_use)
}
