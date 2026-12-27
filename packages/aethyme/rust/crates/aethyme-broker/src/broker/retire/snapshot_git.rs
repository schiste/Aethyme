//! Bounded Git input and the snapshot restore a test can fail.

use super::*;

/// Run `git args` in `dir` with the file `input` as its standard input,
/// bounded in time and in output; its standard output.
pub(super) fn git_bytes_with_input(
    dir: &Path,
    args: &[&str],
    input: &Path,
) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(input)
        .map_err(|error| format!("cannot open {}: {error}", input.display()))?;
    let mut command = crate::git::git_command();
    command.args(args).current_dir(dir);
    match crate::bounded_output::output_with_input_limited(
        &mut command,
        file,
        crate::git::git_timeout(),
        64 * 1024 * 1024,
    ) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) if output.status.success() => {
            Ok(output.stdout)
        }
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Ok(_) => Err(format!("git {}: stopped at its limit", args.join(" "))),
        Err(error) => Err(format!("git {}: {error}", args.join(" "))),
    }
}

/// [`super::snapshot::restore_from_snapshot`], which a test can make fail.
pub(super) fn restore_snapshot_into(
    folder: &Path,
    session_id: i64,
    deadline: Instant,
) -> Result<super::super::snapshot::RestoreReport, super::super::snapshot::RestoreError> {
    #[cfg(test)]
    if FAIL_SNAPSHOT_RESTORE.with(std::cell::Cell::get) {
        return Err(super::super::snapshot::RestoreError::NoSnapshot);
    }
    super::super::snapshot::restore_from_snapshot(folder, session_id, deadline)
}
