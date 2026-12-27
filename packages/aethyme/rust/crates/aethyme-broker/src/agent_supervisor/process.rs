//! Starting the supervised process.

use super::*;

#[cfg(unix)]
pub(crate) fn process(
    command: &str,
    worktree: &Path,
    log: &std::fs::File,
    executable: Option<&Path>,
) -> io::Result<(std::process::Command, String)> {
    use std::os::unix::fs::MetadataExt as _;
    ensure_supported()?;
    if command.len() > 16 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "agent command exceeds 16 KiB",
        ));
    }
    let repo = crate::git::GitRepo::discover(worktree).map_err(io::Error::other)?;
    let metadata = log.metadata()?;
    let launch = Launch {
        executable: resolve_executable(executable)?,
        repository: repo.main_root().map_err(io::Error::other)?.canonicalize()?,
        common_dir: repo
            .git_common_dir()
            .map_err(io::Error::other)?
            .canonicalize()?,
        worktree: worktree.canonicalize()?,
        command: command.to_owned(),
        nonce: format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos()
        ),
        log_device: metadata.dev(),
        log_inode: metadata.ino(),
    };
    let payload = serde_json::to_string(&launch).map_err(io::Error::other)?;
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "agent launch payload exceeds 64 KiB",
        ));
    }
    let mut process = std::process::Command::new(&launch.executable);
    // Opt in: older launchers must not see a frame they cannot parse.
    process.env("AETHYME_AGENT_SUPERVISOR_PROGRESS", "1");
    #[cfg(not(test))]
    process.arg(FLAG).arg(payload);
    #[cfg(test)]
    if executable.is_none() {
        process
            .args([
                "--exact",
                "agent_supervisor::tests::supervisor_child_fixture",
                "--nocapture",
                "--quiet",
            ])
            .env("AETHYME_TEST_AGENT_SUPERVISOR_PAYLOAD", payload);
    } else {
        process.arg(FLAG).arg(payload);
    }
    Ok((process, launch.nonce))
}

#[cfg(not(unix))]
pub(crate) fn process(
    _: &str,
    _: &Path,
    _: &std::fs::File,
    _: Option<&Path>,
) -> io::Result<(std::process::Command, String)> {
    ensure_supported()?;
    unreachable!()
}
