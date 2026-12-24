//! The paths a worktree has changed.

use std::path::Path;

pub(super) fn git(worktree: &Path, args: &[&str]) -> Result<String, String> {
    // The probed honest binary: a PATH wrapper may rewrite `git diff` (#176).
    let output = crate::git::git_command()
        .args(args)
        .current_dir(worktree)
        .output()
        .map_err(|error| format!("git {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Paths from `git diff --name-status -z -M` output: both sides of a rename
/// or copy, one path otherwise. `-z` keeps paths verbatim; without it Git
/// C-quotes non-ASCII and special characters and no rule would match them.
pub(super) fn name_status_paths(text: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut fields = text.split('\0').filter(|f| !f.is_empty());
    while let Some(status) = fields.next() {
        let count = if status.starts_with('R') || status.starts_with('C') {
            2
        } else {
            1
        };
        paths.extend(fields.by_ref().take(count).map(str::to_string));
    }
    paths
}
