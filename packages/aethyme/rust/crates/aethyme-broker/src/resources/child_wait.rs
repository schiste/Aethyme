//! Waiting for the resource child to exit.

use super::*;

pub(super) const AUTHORITY_LOSS_TERM_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

pub(super) const AUTHORITY_LOSS_KILL_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

const CHILD_REAP_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

pub(super) fn wait_for_child_exit(
    process: &mut ResourceChild,
    timeout: std::time::Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(status) = process.child.try_wait()? {
            return Ok(Some(status));
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        std::thread::sleep((deadline - now).min(CHILD_REAP_POLL_INTERVAL));
    }
}
