//! Reading changed and conflicted paths from jj.

use super::*;

/// The paths whose content in the workspace's `@` differs from `git_head`,
/// one per line. An inspection: new files are left untracked, because JJ
/// would otherwise mark each one intent-to-add in the checkout's Git index.
/// Git status already reports them.
pub(crate) fn working_copy_changes(worktree: &Path, git_head: &str) -> Result<String, String> {
    run_jj(
        worktree,
        &[
            "--config",
            "snapshot.auto-track=none()",
            "diff",
            "--from",
            git_head,
            "--to",
            "@",
            "--name-only",
        ],
    )
}

pub(crate) fn parse_conflicted_file_paths_json(output: &str) -> Result<Vec<String>, String> {
    let mut files = serde_json::from_str::<Vec<String>>(output)
        .map_err(|error| format!("JJ returned invalid conflicted file JSON: {error}"))?;
    files.sort();
    files.dedup();
    Ok(files)
}
