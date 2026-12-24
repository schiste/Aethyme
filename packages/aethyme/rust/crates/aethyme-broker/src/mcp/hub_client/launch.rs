use super::*;

/// The environment the hub gets: what it needs to find its state and run
/// tools, not the agent's whole environment.
pub fn hub_environment() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    std::env::vars_os()
        .filter(|(name, _)| {
            name.to_str().is_some_and(|name| {
                matches!(
                    name,
                    "PATH"
                        | "HOME"
                        | "USER"
                        | "LOGNAME"
                        | "TMPDIR"
                        | "LANG"
                        | "LC_ALL"
                        | "AETHYME_HOST_STATE_DIR"
                        | "AETHYME_HOST_CACHE_DIR"
                ) || name.starts_with("XDG_")
                    || name.starts_with("LC_")
            })
        })
        .collect()
}

/// Runs in the hub between fork and exec: a new session, detached from the
/// agent's terminal and process group.
pub(super) fn new_session() -> io::Result<()> {
    // SAFETY: called in the forked child before exec; setsid is
    // async-signal-safe and takes no pointers.
    if unsafe { libc::setsid() } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `aethyme mcp hub launch <directory>`: start `hub serve` in its own
/// session and return without waiting for it.
pub fn launch(directory: &Path) -> io::Result<()> {
    let paths = HubPaths::new(directory);
    let executable = std::env::current_exe()?.canonicalize()?;
    let log = transport::private_coordination_file(&paths.log)?;
    let mut command = Command::new(executable);
    command
        .args(["mcp", "hub", "serve"])
        .arg(directory)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    // SAFETY: `new_session` only calls setsid, which is async-signal-safe.
    unsafe {
        command.pre_exec(new_session);
    }
    command.spawn().map(drop)
}
