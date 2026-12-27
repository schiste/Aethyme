//! Running the bounded open-file listing.

use super::*;

/// Runtime and output bounds for a system-wide process-use observation.
pub(super) const OPEN_FILE_SNAPSHOT_BUDGET: Duration = Duration::from_secs(10);

const OPEN_FILE_SNAPSHOT_MAX_STREAM_BYTES: usize = 16 * 1024 * 1024;

/// One bounded, system-wide `lsof` snapshot filtered to names beneath `root`.
///
/// `lsof +D` is intentionally avoided: it walks the complete cache tree. The
/// command is supervised by `bounded_output`, and timeout, output-limit,
/// nonzero-exit, malformed, or empty results remain `Incomplete` rather than
/// being interpreted as no process use.
pub(crate) fn open_file_snapshot_under(root: &Path) -> OpenFileSnapshot {
    open_file_snapshot_under_with_budget(root, OPEN_FILE_SNAPSHOT_BUDGET)
}

/// Make one bounded system-wide `lsof` observation within the caller's
/// remaining maintenance budget. A zero budget does not start the process.
pub(crate) fn open_file_snapshot_under_with_budget(
    root: &Path,
    budget: Duration,
) -> OpenFileSnapshot {
    open_file_snapshot_under_with_limit(root, budget, OPEN_FILE_SNAPSHOT_BUDGET)
}

/// [`open_file_snapshot_under_with_budget`] with `limit` in place of the
/// 10 s cap, for a caller that retries an observation `lsof` could not
/// finish in 10 s on a loaded host (the checkout retirement run).
pub(crate) fn open_file_snapshot_under_with_limit(
    root: &Path,
    budget: Duration,
    limit: Duration,
) -> OpenFileSnapshot {
    let budget = budget.min(limit);
    if budget.is_zero() {
        return incomplete_open_file_snapshot("maintenance deadline left no time for lsof");
    }
    // `lsof` lives in /usr/sbin on macOS, which a trimmed PATH (a launchd
    // job, a test harness) leaves out; the standard locations are tried too
    // (#588). A successfully spawned but incomplete listing is not retried as
    // another binary and never becomes a successful empty snapshot.
    for program in ["lsof", "/usr/sbin/lsof", "/usr/bin/lsof", "/sbin/lsof"] {
        let mut command = std::process::Command::new(program);
        command.args(["-w", "-n", "-P", "-F0pcfnt"]);
        match crate::bounded_output::output_limited(
            &mut command,
            budget,
            OPEN_FILE_SNAPSHOT_MAX_STREAM_BYTES,
        ) {
            Ok(output) => return snapshot_from_lsof_capture(output, root, budget),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return incomplete_open_file_snapshot(format!(
                    "could not run lsof ({program}): {error}"
                ));
            }
        }
    }
    incomplete_open_file_snapshot("lsof was not found in PATH or standard locations")
}

pub(super) fn snapshot_from_lsof_capture(
    output: crate::bounded_output::LimitedOutput,
    root: &Path,
    budget: Duration,
) -> OpenFileSnapshot {
    match output {
        crate::bounded_output::LimitedOutput::Completed(output) => parse_lsof_output(
            output.status.success(),
            &output.stdout,
            &output.stderr,
            root,
        ),
        crate::bounded_output::LimitedOutput::Deadline => incomplete_open_file_snapshot(format!(
            "lsof exceeded its {} second time limit",
            budget.as_secs()
        )),
        crate::bounded_output::LimitedOutput::OutputLimit => {
            incomplete_open_file_snapshot(format!(
                "lsof output exceeded its {} MiB limit",
                OPEN_FILE_SNAPSHOT_MAX_STREAM_BYTES / (1024 * 1024)
            ))
        }
    }
}
