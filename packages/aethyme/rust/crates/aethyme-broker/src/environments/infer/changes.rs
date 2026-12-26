//! The paths a worktree has changed.

use std::path::Path;

pub(super) fn git(worktree: &Path, args: &[&str]) -> Result<String, String> {
    let stdout = crate::environments::git_output(worktree, args)?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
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
