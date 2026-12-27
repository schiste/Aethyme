//! Small Git reads for rendering.

use super::*;

pub(in super::super) fn short_commit(commit: &str) -> &str {
    &commit[..12.min(commit.len())]
}

pub(in super::super) fn git_output(root: &Path, args: &[&str]) -> Result<String, UsageError> {
    let output = crate::git::git_command()
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|error| UsageError::Message(format!("git {}: {error}", args.join(" "))))?;
    if !output.status.success() {
        return Err(UsageError::Message(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

pub(in super::super) fn git_lines(root: &Path, args: &[&str]) -> Result<Vec<String>, UsageError> {
    Ok(git_output(root, args)?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(String::from)
        .collect())
}
