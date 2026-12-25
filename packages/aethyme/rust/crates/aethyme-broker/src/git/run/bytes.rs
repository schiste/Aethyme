//! Running a command and returning its bytes.

use super::*;

pub(in super::super) fn run_git_bytes(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    let mut command = git_command();
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let output = run_git_command_output(command, args, git_timeout())?;
    Ok(output.stdout)
}

/// Run Git with bounded, file-backed stdin. Path lists use NUL separators so
/// repository names do not need to be UTF-8 or line-safe.
pub(in super::super) fn run_git_bytes_with_stdin(
    cwd: &Path,
    args: &[&str],
    input: &[u8],
) -> Result<Vec<u8>, GitError> {
    let args_display = args.join(" ");
    if input.len() > MAX_GIT_BATCH_INPUT_BYTES {
        return Err(GitError::Git {
            args: args_display,
            stderr: format!("Git stdin exceeded {MAX_GIT_BATCH_INPUT_BYTES} bytes"),
        });
    }
    let started = Instant::now();
    let deadline = effective_git_deadline(&args_display, git_timeout(), started)?;
    let mut input_file = tempfile::tempfile().map_err(|source| GitError::Spawn {
        args: format!("stage stdin for git {args_display}"),
        source,
    })?;
    input_file
        .write_all(input)
        .and_then(|()| input_file.seek(SeekFrom::Start(0)).map(|_| ()))
        .map_err(|source| GitError::Spawn {
            args: format!("stage stdin for git {args_display}"),
            source,
        })?;
    let budget = remaining_git_budget(&args_display, deadline)?;
    let mut command = git_command();
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let output = crate::bounded_output::output_with_input_limited(
        &mut command,
        input_file,
        budget,
        MAX_GIT_BATCH_OUTPUT_BYTES,
    )
    .map_err(|source| GitError::Spawn {
        args: args_display.clone(),
        source,
    })?;
    let output = match output {
        crate::bounded_output::LimitedOutput::Completed(output) => output,
        crate::bounded_output::LimitedOutput::Deadline => {
            note_git_timeout();
            return Err(GitError::timed_out_running(
                args_display,
                Some(cwd),
                started,
                deadline_is_outer(deadline),
                budget,
            ));
        }
        crate::bounded_output::LimitedOutput::OutputLimit => {
            return Err(GitError::Git {
                args: args_display,
                stderr: format!(
                    "Git output exceeded {MAX_GIT_BATCH_OUTPUT_BYTES} bytes per stream"
                ),
            });
        }
    };
    if !output.status.success() {
        return Err(GitError::Git {
            args: args_display,
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output.stdout)
}
