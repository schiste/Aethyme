//! Which process ran this command.

/// The name of the process that ran this command: its parent's executable
/// name, so a caller that polls an expensive form can be identified. Only the
/// final path component is kept -- never arguments, never a directory -- and
/// it is cut to 64 characters of `[A-Za-z0-9._+-]`. `None` when unknown.
pub(in super::super) fn caller_hint() -> Option<String> {
    #[cfg(unix)]
    {
        let raw = parent_process_name(std::os::unix::process::parent_id())?;
        sanitize_process_name(&raw)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
fn parent_process_name(pid: u32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()
}

/// `ps -o comm=` prints the executable (on macOS its full path) without
/// arguments; only its last component survives `sanitize_process_name`.
#[cfg(all(unix, not(target_os = "linux")))]
fn parent_process_name(pid: u32) -> Option<String> {
    let output = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) fn sanitize_process_name(raw: &str) -> Option<String> {
    let name = raw.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    // A login shell is reported as `-zsh`.
    let name = name.trim_start_matches('-');
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
        .take(64)
        .collect();
    (!name.is_empty()).then_some(name)
}
