//! A Git command cut off from ambient configuration.

use super::*;

fn isolated_graph_git_command(cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(&git_program().program);
    configure_isolated_graph_git_command(&mut command);
    command.current_dir(cwd).args(args);
    command
}

/// Add the command-line and environment fences used for private graph
/// snapshots. This does not mutate the broker process environment.
pub(in super::super) fn configure_isolated_graph_git_command(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if is_git_environment_key(&key) {
            command.env_remove(key);
        }
    }
    let null_device = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let hooks_path = format!("core.hooksPath={null_device}");
    command
        .args([
            "--no-replace-objects",
            "-c",
            hooks_path.as_str(),
            "-c",
            "core.fsmonitor=false",
            "-c",
            "gc.auto=0",
            "-c",
            "maintenance.auto=false",
            "-c",
            "submodule.recurse=false",
            "-c",
            "core.autocrlf=false",
        ])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", null_device)
        .env("GIT_CONFIG_GLOBAL", null_device)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env(
            "GIT_GRAFT_FILE",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        );
}

pub(in super::super) fn run_isolated_graph_git(
    cwd: &Path,
    args: &[&str],
) -> Result<Vec<u8>, GitError> {
    let mut command = isolated_graph_git_command(cwd, args);
    let budget = active_git_deadline().map_or_else(git_timeout, |deadline| {
        git_timeout().min(deadline.saturating_duration_since(Instant::now()))
    });
    let started = Instant::now();
    match crate::bounded_output::output_limited(&mut command, budget, 16 * 1024 * 1024).map_err(
        |source| GitError::Spawn {
            args: args.join(" "),
            source,
        },
    )? {
        crate::bounded_output::LimitedOutput::Completed(output) => {
            if !output.status.success() {
                return Err(GitError::Git {
                    args: args.join(" "),
                    stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                });
            }
            Ok(output.stdout)
        }
        crate::bounded_output::LimitedOutput::Deadline => Err(GitError::timed_out_running(
            args.join(" "),
            Some(cwd),
            started,
            outer_deadline_bounds(started, git_timeout()),
            budget,
        )),
        crate::bounded_output::LimitedOutput::OutputLimit => Err(graph_snapshot_error(
            "graph snapshot Git output exceeds 16 MiB",
        )),
    }
}
