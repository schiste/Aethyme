//! Running a command against a private index.

use super::*;

pub(in super::super) fn run_git_bytes_with_index_for_tree_hash(
    cwd: &Path,
    index_file: &str,
    args: &[&str],
    writers_quiescent: &mut bool,
) -> Result<Vec<u8>, GitError> {
    let mut command = git_command();
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_INDEX_FILE", index_file);

    #[cfg(unix)]
    {
        let output =
            run_git_process_output_in_owned_group(command, args, git_timeout(), writers_quiescent)?;
        if !output.status.success() {
            return Err(GitError::Git {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        Ok(output.stdout)
    }
    #[cfg(not(unix))]
    {
        // This platform cannot attest owned-group quiescence. Its automatic
        // artifact-use consumers remain disabled.
        *writers_quiescent = false;
        let output = run_git_command_output(command, args, git_timeout())?;
        Ok(output.stdout)
    }
}

pub(in super::super) fn run_git_with_index_for_tree_hash(
    cwd: &Path,
    index_file: &str,
    args: &[&str],
    writers_quiescent: &mut bool,
) -> Result<String, GitError> {
    #[cfg(unix)]
    {
        run_git_with_index_in_owned_group(cwd, index_file, args, writers_quiescent)
    }
    #[cfg(not(unix))]
    {
        // This platform cannot attest owned-group quiescence. Its automatic
        // artifact-use consumers remain disabled.
        *writers_quiescent = false;
        run_git_with_index(cwd, index_file, args)
    }
}

#[cfg(unix)]
fn run_git_with_index_in_owned_group(
    cwd: &Path,
    index_file: &str,
    args: &[&str],
    writers_quiescent: &mut bool,
) -> Result<String, GitError> {
    let mut command = git_command();
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_INDEX_FILE", index_file);
    let output =
        run_git_process_output_in_owned_group(command, args, git_timeout(), writers_quiescent)?;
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

pub(super) fn run_git_inner(
    cwd: &Path,
    index_file: Option<&str>,
    args: &[&str],
) -> Result<String, GitError> {
    let mut command = git_command();
    // No opportunistic index refresh: `git status` and friends otherwise
    // rewrite a checkout's index when file stats moved, and the broker reads
    // that index's mtime as evidence the session's agent is working. Merely
    // looking at a stale session (status, lease refresh) made it read as
    // active again for the next two hours.
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0");
    if let Some(index) = index_file {
        command.env("GIT_INDEX_FILE", index);
    }
    run_git_command(command, args, git_timeout())
}
