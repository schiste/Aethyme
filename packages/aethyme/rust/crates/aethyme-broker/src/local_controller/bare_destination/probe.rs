//! The trusted Git probe of a bare destination.

use super::*;

pub(super) fn trusted_git_probe(
    repository: &Path,
    args: &[&str],
    operation: &str,
) -> Result<Output, ControllerError> {
    let mut command = git_command();
    command
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", null_config_path())
        .env("GIT_CONFIG_GLOBAL", null_config_path())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-C")
        .arg(repository)
        .args(args);
    match output_limited(&mut command, PROBE_BUDGET, MAX_PROBE_STREAM_BYTES)
        .map_err(|error| rejected(format!("could not run trusted Git {operation}: {error}")))?
    {
        LimitedOutput::Completed(output) if output.status.success() => Ok(output),
        LimitedOutput::Completed(output) => Err(rejected(format!(
            "Git {operation} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
        LimitedOutput::Deadline => Err(rejected(format!("Git {operation} exceeded its deadline"))),
        LimitedOutput::OutputLimit => Err(rejected(format!(
            "Git {operation} exceeded its output limit"
        ))),
    }
}

pub(super) fn single_bare_worktree_record(path: &Path) -> Result<Vec<u8>, ControllerError> {
    let path = path
        .to_str()
        .ok_or_else(|| rejected("canonical endpoint path is not UTF-8"))?;
    let mut expected = b"worktree ".to_vec();
    expected.extend_from_slice(path.as_bytes());
    expected.extend_from_slice(b"\0bare\0\0");
    Ok(expected)
}

pub(super) fn rejected(reason: impl std::fmt::Display) -> ControllerError {
    ControllerError::Canonical(format!("local Git publication endpoint rejected: {reason}"))
}

pub(super) fn null_config_path() -> &'static str {
    #[cfg(windows)]
    {
        "NUL"
    }
    #[cfg(not(windows))]
    {
        "/dev/null"
    }
}
