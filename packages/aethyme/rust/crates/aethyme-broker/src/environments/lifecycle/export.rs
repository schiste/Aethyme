//! Exporting a commit and reading the clock.

use std::path::Path;

/// Export `commit` from the repository at `main_root` into `into` without
/// registering a worktree.
pub(in crate::environments) fn export_commit(
    main_root: &Path,
    commit: &str,
    into: &Path,
) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut archive = Command::new("git")
        .args(["archive", "--format=tar", commit])
        .current_dir(main_root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git archive: {e}"))?;
    let stdout = archive
        .stdout
        .take()
        .ok_or("git archive produced no output")?;
    let status = Command::new("tar")
        .args(["-x", "-f", "-"])
        .current_dir(into)
        .stdin(stdout)
        .status()
        .map_err(|e| format!("tar: {e}"))?;
    let archived = archive.wait_with_output().map_err(|e| e.to_string())?;
    if !archived.status.success() {
        return Err(format!(
            "git archive {commit} failed: {}",
            String::from_utf8_lossy(&archived.stderr).trim()
        ));
    }
    if !status.success() {
        return Err(format!("tar exited {status}"));
    }
    Ok(())
}

pub(in crate::environments) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
