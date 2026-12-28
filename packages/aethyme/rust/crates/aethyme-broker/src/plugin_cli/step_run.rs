//! Running one step of an install or removal, within a time limit.

use super::*;
use crate::bounded_output::{lead_own_process_group, poll_deadline_child, stop_deadline_child};
use std::time::{Duration, Instant};

/// How long one step may take: adding the marketplace clones a repository,
/// so this only ends a program that no longer answers.
pub(super) const STEP_LIMIT: Duration = Duration::from_secs(300);

const STEP_POLL: Duration = Duration::from_millis(50);

/// Run `command` on this terminal and say whether it succeeded. A program
/// still running at `limit` is stopped, which is an error even for a step
/// whose failure is tolerated: the next step would ask the same program.
pub(super) fn run_step(
    command: &mut Command,
    shown: &str,
    limit: Duration,
) -> Result<bool, String> {
    let owned_group = lead_own_process_group(command);
    let Ok(mut child) = command.spawn() else {
        return Ok(false);
    };
    let deadline = Instant::now() + limit;
    loop {
        match poll_deadline_child(&mut child, owned_group, true) {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(STEP_POLL),
            Ok(None) => {
                crate::phase_telemetry::add("plugin_step_timed_out", limit);
                crate::warn_unrecorded(
                    "stop a plugin step past its time limit",
                    stop_deadline_child(&mut child, owned_group),
                );
                return Err(format!(
                    "`{shown}` did not finish within {} s and was stopped",
                    limit.as_secs()
                ));
            }
            Err(error) => {
                crate::warn_unrecorded(
                    "stop a plugin step that could not be polled",
                    stop_deadline_child(&mut child, owned_group),
                );
                return Err(format!("`{shown}` could not be followed: {error}"));
            }
        }
    }
}
