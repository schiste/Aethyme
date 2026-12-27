//! What a train conflict touched.

use super::*;

pub(super) fn conflict_change_ids(workspace: &Path) -> Result<Vec<String>, String> {
    // Resolved conflicts can remain in ancestors; only the assembled `@`
    // tree determines whether this train still needs conflict ejection.
    let output = jj_output(
        workspace,
        &[
            "log",
            "-r",
            "conflicts() & @",
            "--no-graph",
            "-T",
            "change_id ++ \"\\n\"",
        ],
    )?;
    let mut ids = output
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

pub(super) fn conflict_files(
    workspace: &Path,
    change_ids: &[String],
) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for change_id in change_ids {
        // `jj resolve --list` is a human table whose descriptions follow each
        // path, so parsing its last token loses the actual conflict path. JJ's
        // commit template exposes the same conflict paths as serializable data.
        let output = jj_output(
            workspace,
            &[
                "log",
                "-r",
                change_id,
                "--no-graph",
                "-T",
                "json(self.conflicted_files().map(|file| file.path()))",
            ],
        )?;
        let mut revision_files = crate::vcs::parse_conflicted_file_paths_json(&output)?;
        files.append(&mut revision_files);
    }
    files.sort();
    files.dedup();
    Ok(files)
}

pub(super) fn changed_paths(workspace: &Path, base: &str, head: &str) -> Vec<String> {
    GitRepo::discover(workspace)
        .and_then(|repo| repo.changed_between(base, head))
        .unwrap_or_default()
}

pub(super) fn jj_output(workspace: &Path, args: &[&str]) -> Result<String, String> {
    crate::vcs::run_jj(workspace, args)
}
