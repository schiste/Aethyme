//! The migration diff and proposed file bytes.

use super::*;

pub(super) fn render_migration_diff(
    repo: &Path,
    planned_paths: &[String],
) -> Result<String, String> {
    if planned_paths.is_empty() {
        return Ok(String::new());
    }
    let staged = Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null", "add", "-f", "-A", "--"])
        .args(planned_paths)
        .current_dir(repo)
        .output()
        .map_err(|error| format!("stage proposed migration tree: {error}"))?;
    if !staged.status.success() {
        return Err(format!(
            "stage proposed migration tree: {}",
            String::from_utf8_lossy(&staged.stderr).trim()
        ));
    }
    let rendered = Command::new("git")
        .args([
            "-c",
            "color.ui=false",
            "diff",
            "--cached",
            "--binary",
            "--full-index",
            "--no-ext-diff",
            "--no-textconv",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
        ])
        .args(planned_paths)
        .current_dir(repo)
        .output()
        .map_err(|error| format!("render proposed migration diff: {error}"))?;
    if !rendered.status.success() {
        return Err(format!(
            "render proposed migration diff: {}",
            String::from_utf8_lossy(&rendered.stderr).trim()
        ));
    }
    String::from_utf8(rendered.stdout)
        .map_err(|_| "proposed migration diff is not valid UTF-8".to_string())
}

pub(super) fn collect_proposed_outputs(
    repo: &Path,
    changes: &[RepositoryTreeChange],
) -> Result<Vec<ProposedOutput>, String> {
    changes
        .iter()
        .filter(|change| change.action != RepositoryTreeAction::Unchanged)
        .map(|change| {
            let bytes =
                if change.action == RepositoryTreeAction::Delete {
                    None
                } else {
                    Some(std::fs::read(repo.join(&change.path)).map_err(|error| {
                        format!("read proposed output {}: {error}", change.path)
                    })?)
                };
            Ok(ProposedOutput {
                path: change.path.clone(),
                action: change.action,
                bytes,
                file_mode: change.file_mode.clone(),
            })
        })
        .collect()
}
