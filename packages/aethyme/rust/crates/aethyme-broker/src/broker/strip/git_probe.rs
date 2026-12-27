//! One bounded read-only Git probe.

use super::*;

#[cfg(test)]
pub(crate) fn set_probes_fail_for_tests(fail: bool) {
    PROBES_FAIL.with(|cell| cell.set(fail));
}

/// Run one read-only Git probe in `worktree` under `deadline`; returns its
/// exit code and bounded stdout. Anything but a completed run is an error.
pub(super) fn git_probe(
    worktree: &Path,
    args: &[&str],
    deadline: Instant,
) -> Result<(i32, Vec<u8>), String> {
    #[cfg(test)]
    if PROBES_FAIL.with(std::cell::Cell::get) {
        return Err(format!("git {}: failed for the test", args.join(" ")));
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(format!("git {}: out of time", args.join(" ")));
    }
    let mut command = crate::git::readonly_listing_command(worktree, args);
    match crate::bounded_output::output_limited(
        &mut command,
        remaining
            .min(STRIP_PROBE_TIMEOUT)
            .min(crate::git::git_timeout()),
        STRIP_PROBE_OUTPUT_MAX,
    ) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => {
            Ok((output.status.code().unwrap_or(-1), output.stdout))
        }
        Ok(crate::bounded_output::LimitedOutput::Deadline) => {
            Err(format!("git {}: out of time", args.join(" ")))
        }
        Ok(crate::bounded_output::LimitedOutput::OutputLimit) => {
            Err(format!("git {}: output over its limit", args.join(" ")))
        }
        Err(error) => Err(format!("git {}: {error}", args.join(" "))),
    }
}
