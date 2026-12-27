use super::*;

// --- start / status / stop -------------------------------------------------

/// The 0600 state file's content: who the front door says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Recorded {
    pub(super) pid: u32,
    pub(super) port: u16,
}

/// Reads the state file the front door wrote. It must be a regular file
/// (not a symlink), owned by this user and not readable by anyone else:
/// otherwise another user could name the pid and port we then trust.
pub(super) fn read_state(directory: &Path) -> Result<Recorded, String> {
    use std::os::unix::fs::MetadataExt;
    let path = directory.join(STATE_FILE);
    let metadata = std::fs::symlink_metadata(&path).map_err(|_| "no_state_file".to_string())?;
    // SAFETY: geteuid has no arguments and cannot fail.
    let me = unsafe { libc::geteuid() };
    if !metadata.file_type().is_file() || metadata.uid() != me || metadata.mode() & 0o077 != 0 {
        return Err("state_file_not_private".into());
    }
    let text = std::fs::read_to_string(&path).map_err(|_| "state_file_unreadable".to_string())?;
    let state: Value = serde_json::from_str(&text).map_err(|_| "state_file_invalid".to_string())?;
    let field = |name: &str| state.get(name).and_then(Value::as_u64);
    let pid = field("pid").and_then(|pid| u32::try_from(pid).ok());
    let port = field("port").and_then(|port| u16::try_from(port).ok());
    match (pid, port) {
        (Some(pid), Some(port)) if pid > 1 && port != 0 => Ok(Recorded { pid, port }),
        _ => Err("state_file_invalid".into()),
    }
}

pub(super) fn recorded_port(directory: &Path) -> Option<u16> {
    read_state(directory).ok().map(|state| state.port)
}

/// `(owner uid, command line)` of a process, from `ps`.
pub(super) fn process_facts(pid: u32) -> Option<(u32, String)> {
    let output = Command::new("/bin/ps")
        .args([
            "-ww",
            "-o",
            "uid=",
            "-o",
            "command=",
            "-p",
            &pid.to_string(),
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let line = text.lines().next()?.trim_start();
    let (uid, command) = line.split_once(char::is_whitespace)?;
    Some((uid.parse().ok()?, command.trim().to_string()))
}
