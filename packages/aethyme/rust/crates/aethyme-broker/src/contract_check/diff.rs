//! Reading the diff to judge.

use super::*;

/// The broker checks an immutable merged candidate; ordinary invocations must
/// continue to inspect staged and unstaged work as well.
pub(super) fn read_requested_diff(
    repo_root: &Path,
    base: &str,
    committed: bool,
) -> Result<Vec<String>, String> {
    if committed {
        read_diff_between(repo_root, base, "HEAD")
    } else {
        read_diff(repo_root, base)
    }
}

/// Return the unified diff of the working tree against `base`.
fn read_diff(repo_root: &Path, base: &str) -> Result<Vec<String>, String> {
    unified_diff(repo_root, &[base])
}

/// Return the unified diff between two commits, ignoring the working tree.
pub(super) fn read_diff_between(
    repo_root: &Path,
    base: &str,
    head: &str,
) -> Result<Vec<String>, String> {
    unified_diff(repo_root, &[base, head])
}

fn unified_diff(repo_root: &Path, revisions: &[&str]) -> Result<Vec<String>, String> {
    let output = crate::git::git_command()
        .args(["diff", "--unified=0"])
        .args(revisions)
        .args(["--", "."])
        .current_dir(repo_root)
        .output()
        .map_err(|e| format!("git diff failed to spawn: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "git diff failed".to_string()
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_string)
        .collect())
}
