//! The launch payload and resolving the executable.

use super::*;

#[cfg(unix)]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Launch {
    pub(super) executable: PathBuf,
    pub(super) repository: PathBuf,
    pub(super) common_dir: PathBuf,
    pub(super) worktree: PathBuf,
    pub(super) command: String,
    pub(super) nonce: String,
    pub(super) log_device: u64,
    pub(super) log_inode: u64,
}

/// Dispatch the inline-exec, agent-start and agent-cleanup protocols before
/// normal CLI parsing, compatibility checks or broker opens. Unknown reserved
/// protocol versions fail closed rather than becoming commands.
pub fn dispatch(args: &[String]) -> Option<u8> {
    if let Some(code) = crate::inline_exec_supervisor::dispatch(args) {
        return Some(code);
    }
    if !args.first()?.starts_with("--aethyme-agent-supervisor") {
        return None;
    }
    if args.len() != 2 {
        return Some(125);
    }
    #[cfg(unix)]
    if args[0] == CLEANUP_FLAG {
        return Some(cleanup_watcher(&args[1]).unwrap_or(125));
    }
    if args[0] != FLAG {
        return Some(125);
    }
    #[cfg(unix)]
    return Some(run(&args[1]).unwrap_or(125));
    #[cfg(not(unix))]
    Some(125)
}

pub(crate) fn ensure_supported() -> io::Result<()> {
    if cfg!(unix) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "bounded agent supervision requires Unix",
        ))
    }
}

/// Resolve an exact local executable. The caller chooses its trust/version
/// policy; this private protocol never searches PATH or guesses an installation.
pub(crate) fn resolve_executable(explicit: Option<&Path>) -> io::Result<std::path::PathBuf> {
    ensure_supported()?;
    let executable = match explicit {
        Some(path) => path.to_path_buf(),
        None => std::env::current_exe()?,
    }
    .canonicalize()?;
    let metadata = executable.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "agent supervisor executable is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "agent supervisor file is not executable",
            ));
        }
    }
    Ok(executable)
}
