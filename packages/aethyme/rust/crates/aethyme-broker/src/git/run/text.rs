//! Running a command and returning its text.

use super::*;

pub(in super::super) fn run_git(cwd: &Path, args: &[&str]) -> Result<String, GitError> {
    if active_git_deadline().is_some() || GRAPH_VERIFICATION_GIT.with(std::cell::Cell::get) {
        return run_git_inner(cwd, None, args);
    }
    crate::status_reads::git_identity(cwd, args, || run_git_inner(cwd, None, args))
}

/// Run Git within `budget` alone: unlike [`run_git`], an enclosing command
/// deadline does not shorten it. For the primary-checkout move, which must
/// not be cut off between its steps by a short inspection budget.
pub(in super::super) fn run_git_own_bound(
    cwd: &Path,
    args: &[&str],
    budget: Duration,
) -> Result<String, GitError> {
    let mut command = git_command();
    command.args(args).current_dir(cwd);
    let started = Instant::now();
    let output = crate::bounded_output::output_within(&mut command, budget).map_err(|source| {
        GitError::Spawn {
            args: args.join(" "),
            source,
        }
    })?;
    let Some(output) = output else {
        note_git_timeout();
        return Err(GitError::timed_out_running(
            args.join(" "),
            Some(cwd),
            started,
            false,
            budget,
        ));
    };
    if !output.status.success() {
        return Err(GitError::Git {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string())
}

/// Like [`run_git`] but against a private index file (GIT_INDEX_FILE) so
/// staging operations never disturb the checkout's real index.
pub(in super::super) fn run_git_with_index(
    cwd: &Path,
    index_file: &str,
    args: &[&str],
) -> Result<String, GitError> {
    run_git_inner(cwd, Some(index_file), args)
}

/// Run a prepared git `command` within `budget`, killing it on expiry.
pub(in super::super) fn run_git_command(
    command: Command,
    args: &[&str],
    budget: Duration,
) -> Result<String, GitError> {
    let output = run_git_command_output(command, args, budget)?;
    // trim_end ONLY: porcelain status lines carry significant leading spaces.
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string())
}
