//! Spawning a child in an owned group.

use super::*;

/// One owned-group spawn at a time in this process.
///
/// A spawn that overlaps another can leave the other's pipe ends open in the
/// new child: on macOS a pipe is not close-on-exec until after it is created,
/// and elsewhere the forked child holds them until it execs. Those probes then
/// look as if a descendant kept their output open after their group was gone,
/// and an unproven cleanup refuses the gate, so concurrent profile probes
/// failed gate dispatch at random.
///
/// Every bounded capture ([`output_limited`], which the process-table
/// snapshot uses) and the long-lived background spawns that may run on
/// another thread meanwhile (the environment supervisor) spawn under it too:
/// a supervisor started from a report command's background thread while
/// `ps` was being spawned inherited `ps`'s output pipe and lived for
/// minutes, so the snapshot never saw end-of-file, hit its two-second
/// deadline and judged every holder unknown (`holder_process_table_failed`
/// in `status` and `agents` only, the commands that start the supervisor).
#[cfg(unix)]
pub(super) static OWNED_GROUP_SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Spawn `command` under the process-wide spawn lock ([`OWNED_GROUP_SPAWN`]
/// on Unix), so no other spawn of this process can inherit its pipes.
/// Counted as `process_spawn_lock_wait` when it had to wait.
pub(crate) fn spawn_serialized(command: &mut Command) -> io::Result<Child> {
    #[cfg(unix)]
    {
        let started = Instant::now();
        // The guarded value is empty, so a panicking holder leaves nothing
        // to repair.
        let _spawning = OWNED_GROUP_SPAWN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let waited = started.elapsed();
        if waited >= Duration::from_millis(1) {
            crate::phase_telemetry::add("process_spawn_lock_wait", waited);
        }
        command.spawn()
    }
    #[cfg(not(unix))]
    {
        command.spawn()
    }
}

#[cfg(unix)]
pub(super) fn spawn_in_owned_group(command: &mut Command) -> io::Result<Child> {
    use std::os::unix::process::CommandExt;

    // The guarded value is empty, so a panicking holder leaves nothing to repair.
    let _spawning = OWNED_GROUP_SPAWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
}
