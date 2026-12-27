//! Waiting for the queued repack without holding the host for ever.

use std::process::Child;
use std::time::{Duration, Instant};

/// The longest a queued repack may hold the host's maintenance turn. Every
/// other repository's cleanup waits behind it.
pub(super) const REPACK_LIMIT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RepackEnd {
    Finished,
    Failed,
    TimedOut,
}

/// Wait for `child`; past `limit`, stop it with everything it started. Git
/// removes its own temporary pack and lock on the `SIGTERM` that comes first.
pub(super) fn wait_within(child: &mut Child, owned_group: bool, limit: Duration) -> RepackEnd {
    use crate::bounded_output::{poll_deadline_child, stop_deadline_child};
    let deadline = Instant::now() + limit;
    let mut pause = Duration::from_millis(20);
    loop {
        let end = match poll_deadline_child(child, owned_group, true) {
            Ok(Some(status)) if status.success() => return RepackEnd::Finished,
            Ok(Some(_)) => return RepackEnd::Failed,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(pause.min(deadline.saturating_duration_since(Instant::now())));
                pause = (pause * 2).min(Duration::from_secs(1));
                continue;
            }
            Ok(None) => RepackEnd::TimedOut,
            Err(_) => RepackEnd::Failed,
        };
        crate::warn_unrecorded(
            "stop a queued repack",
            stop_deadline_child(child, owned_group),
        );
        return end;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;

    fn end_of(script: &str, limit: Duration) -> RepackEnd {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let owned = crate::bounded_output::lead_own_process_group(&mut command);
        let mut child = crate::bounded_output::spawn_serialized(&mut command).unwrap();
        wait_within(&mut child, owned, limit)
    }

    #[test]
    fn a_repack_past_its_limit_is_stopped_and_its_exit_is_told_apart() {
        let long = Duration::from_secs(30);
        assert_eq!(end_of("exit 0", long), RepackEnd::Finished);
        assert_eq!(end_of("exit 3", long), RepackEnd::Failed);
        let started = Instant::now();
        assert_eq!(
            end_of("sleep 60", Duration::from_millis(200)),
            RepackEnd::TimedOut
        );
        assert!(started.elapsed() < long);
    }
}
