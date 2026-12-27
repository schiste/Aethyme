//! A child that leads its own group under a deadline.

use super::*;

/// Make the child `command` spawns lead a process group of its own, so that
/// [`stop_deadline_child`] stops everything it started (Git's `pack-objects`,
/// `index-pack`, remote helpers, `ssh`, hook processes) and not only the
/// child. Returns whether it will.
///
/// Unix only. It is skipped, and the child stays in this process's group as
/// before, when this process is the foreground of a controlling terminal (see
/// [`foreground_of_controlling_terminal`]): there an interactive prompt must
/// keep working. Descendants that start a session or group of their own are
/// outside any group cleanup.
#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) fn lead_own_process_group(command: &mut Command) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        if foreground_of_controlling_terminal() {
            crate::phase_telemetry::add("deadline_group_kept_foreground_terminal", Duration::ZERO);
            return false;
        }
        command.process_group(0);
        true
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Poll a deadline-bound child for exit. Without an owned group this is
/// `try_wait`. With one ([`lead_own_process_group`]) an exit is observed
/// without reaping and the leader is reaped only once `reap` is true (the
/// caller has drained its output): until then its zombie keeps the group id
/// reserved, so [`stop_deadline_child`] can still signal the group at the
/// deadline. `Ok(None)` is "still running, or exited and not yet reaped".
#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) fn poll_deadline_child(
    child: &mut Child,
    owned_group: bool,
    reap: bool,
) -> io::Result<Option<ExitStatus>> {
    #[cfg(unix)]
    if owned_group {
        if !reap || !leader_exited_unreaped(child.id())? {
            return Ok(None);
        }
        return child.wait().map(Some);
    }
    child.try_wait()
}

/// Stop a child whose deadline expired, and reap it. The caller must not
/// have reaped it.
///
/// Without an owned group only the child is killed, as before. With one,
/// the whole group gets `SIGTERM`, the leader gets
/// [`DEADLINE_GROUP_TERM_GRACE`] to exit, and the group then gets `SIGKILL`
/// for any member that ignored or outlived the `SIGTERM`. Both signals are
/// sent while the unreaped leader, or its zombie, still reserves the group
/// id, and only then is the leader reaped. Counted by how the leader ended
/// (`deadline_group_kill_*`, see `cross-process-consumers.md`).
#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) fn stop_deadline_child(child: &mut Child, owned_group: bool) -> io::Result<ExitStatus> {
    #[cfg(unix)]
    if owned_group {
        return stop_owned_deadline_group(child);
    }
    if child.kill().is_err() {
        crate::phase_telemetry::add("deadline_child_kill_failed", Duration::ZERO);
    }
    child.wait()
}
