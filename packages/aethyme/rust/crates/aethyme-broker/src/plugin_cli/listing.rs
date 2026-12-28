//! Asking an agent program for its installed plugins, within a time limit.

use super::*;
use crate::bounded_output::{LimitedOutput, output_limited_in_owned_group};
use std::time::Duration;

/// How long an agent program may take to list its plugins. It takes about
/// two seconds at most when it works; `codex plugin list` was seen to never
/// answer, which left `aethyme plugin status` waiting forever.
pub(super) const LISTING_LIMIT: Duration = Duration::from_secs(10);

const LISTING_MAX_BYTES: usize = 4 * 1024 * 1024;

/// The JSON `command` prints, or why it could not be read. `shown` is how
/// the command is named to the user. At the limit the program is stopped
/// with everything it started in its process group.
pub(super) fn read_listing(
    command: &mut Command,
    shown: &str,
    limit: Duration,
) -> Result<serde_json::Value, String> {
    match output_limited_in_owned_group(command.stdin(Stdio::null()), limit, LISTING_MAX_BYTES) {
        Ok(LimitedOutput::Completed(output)) if output.status.success() => {
            serde_json::from_slice(&output.stdout)
                .map_err(|_| format!("`{shown}` printed no readable list"))
        }
        Ok(LimitedOutput::Completed(output)) => {
            Err(format!("`{shown}` failed ({})", output.status))
        }
        Ok(LimitedOutput::Deadline) => {
            crate::phase_telemetry::add("plugin_listing_timed_out", limit);
            Err(format!(
                "`{shown}` did not answer within {} s",
                limit.as_secs()
            ))
        }
        Ok(LimitedOutput::OutputLimit) => Err(format!("`{shown}` printed too much")),
        Err(error) => Err(format!("`{shown}` could not run: {error}")),
    }
}
