//! One snapshot command under its bounds.

use super::*;

/// One Git child for the checkout snapshot (`crate::broker::snapshot`), run
/// through the same deadline-aware process runners as every other Git call.
pub(crate) struct SnapshotGitCall<'a> {
    pub(crate) cwd: &'a Path,
    /// Extra environment, such as `GIT_DIR` and `GIT_WORK_TREE` for an orphan.
    pub(crate) env: &'a [(&'a str, &'a std::ffi::OsStr)],
    /// A private index (`GIT_INDEX_FILE`).
    pub(crate) index: Option<&'a Path>,
    /// Bounded bytes for the child's stdin.
    pub(crate) stdin: Option<&'a [u8]>,
    /// Run in an owned process group, so completion proves clean-filter
    /// descendants are quiescent (the private-index hash discipline).
    pub(crate) owned_group: bool,
}

/// Run `args` as described by `call` and return the finished child. A
/// non-zero exit is the caller's to judge (`rev-parse --verify` answers by
/// it); spawn failures and deadline expiry are errors.
pub(crate) fn run_snapshot_git(
    call: &SnapshotGitCall<'_>,
    args: &[&str],
) -> Result<std::process::Output, GitError> {
    // Unattended, in an agent's checkout: no fsmonitor or hook the repository
    // configures runs, and no stat shortcut is trusted.
    let hooks_off = format!("core.hooksPath={NO_HOOKS_PATH}");
    let mut isolated: Vec<&str> = vec![
        "-c",
        "core.fsmonitor=false",
        "-c",
        &hooks_off,
        "-c",
        "core.untrackedCache=false",
        "-c",
        "core.ignoreStat=false",
        "-c",
        "core.trustctime=true",
        "-c",
        "core.checkStat=default",
    ];
    isolated.extend_from_slice(args);
    let args = isolated.as_slice();
    let mut command = git_command();
    command
        .args(args)
        .current_dir(call.cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    // Routing and configuration injected through the environment are not
    // inherited; the call names what it needs below.
    for name in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(name);
    }
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        if name.starts_with("GIT_CONFIG_KEY_") || name.starts_with("GIT_CONFIG_VALUE_") {
            command.env_remove(name.as_ref());
        }
    }
    for (key, value) in call.env {
        command.env(key, value);
    }
    if let Some(index) = call.index {
        command.env("GIT_INDEX_FILE", index);
    }
    if let Some(input) = call.stdin {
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
        return match output {
            crate::bounded_output::LimitedOutput::Completed(output) => Ok(output),
            crate::bounded_output::LimitedOutput::Deadline => {
                note_git_timeout();
                Err(GitError::timed_out_running(
                    args_display,
                    Some(call.cwd),
                    started,
                    deadline_is_outer(deadline),
                    budget,
                ))
            }
            crate::bounded_output::LimitedOutput::OutputLimit => Err(GitError::Git {
                args: args_display,
                stderr: format!(
                    "Git output exceeded {MAX_GIT_BATCH_OUTPUT_BYTES} bytes per stream"
                ),
            }),
        };
    }
    #[cfg(unix)]
    if call.owned_group {
        let mut quiescent = true;
        return run_git_process_output_in_owned_group(command, args, git_timeout(), &mut quiescent);
    }
    run_git_process_output(command, args, git_timeout())
}
