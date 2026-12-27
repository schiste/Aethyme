//! Running a tool within a time limit.

use super::*;

/// The production runner: own process group, bounded, 4 MiB of output (a
/// `gc sweep` report is printed after its work, and must not end it).
pub fn run_bounded(program: &Path, args: &[&str], timeout: Duration, home: &Path) -> String {
    run_bounded_in(program, args, timeout, home, None)
}

/// [`run_bounded`] with `directory` as the child's working directory.
pub fn run_bounded_in(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    home: &Path,
    directory: Option<&Path>,
) -> String {
    use crate::bounded_output::{LimitedOutput, output_limited_in_owned_group};
    let path = std::env::join_paths(search_path(home)).unwrap_or_default();
    let mut command = Command::new(program);
    command.args(args).env("PATH", path).env("HOME", home);
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    match output_limited_in_owned_group(&mut command, timeout, 4 * 1024 * 1024) {
        Ok(LimitedOutput::Completed(output)) if output.status.success() => "ok".into(),
        Ok(LimitedOutput::Completed(output)) => {
            format!("failed:{}", output.status.code().unwrap_or(-1))
        }
        Ok(LimitedOutput::Deadline) => "timed_out".into(),
        Ok(LimitedOutput::OutputLimit) => "output_limit".into(),
        Err(_) => "spawn_failed".into(),
    }
}
