//! Committing the reviewed outputs.

use super::*;

pub(super) fn commit_enrollment(
    worktree: &Path,
    journal: &EnrollmentJournal,
) -> Result<String, String> {
    let repo = aethyme_broker::GitRepo::discover(worktree).map_err(|error| error.to_string())?;
    let dirty = repo.dirty_paths().map_err(|error| error.to_string())?;
    if dirty.is_empty() {
        let head = repo.head_commit().map_err(|error| error.to_string())?;
        if head == journal.remote_base.exact_sha {
            return Err("reviewed enrollment outputs disappeared before commit".into());
        }
        return Ok(head);
    }
    let unexpected = dirty
        .iter()
        .filter(|path| !journal.planned_paths.iter().any(|planned| planned == *path))
        .cloned()
        .collect::<Vec<_>>();
    if !unexpected.is_empty() {
        return Err(format!(
            "enrollment worker contains unreviewed dirty paths: {}",
            unexpected.join(", ")
        ));
    }
    let mut add = Command::new("git");
    add.args(["add", "-f", "-A", "--"])
        .args(&journal.planned_paths)
        .current_dir(worktree);
    let added = add
        .output()
        .map_err(|error| format!("stage reviewed enrollment: {error}"))?;
    if !added.status.success() {
        return Err(format!(
            "stage reviewed enrollment: {}",
            String::from_utf8_lossy(&added.stderr).trim()
        ));
    }
    let committed = Command::new("git")
        .args([
            "commit",
            "-m",
            "chore(aethyme): enroll repository coordination",
        ])
        .current_dir(worktree)
        .output()
        .map_err(|error| format!("commit reviewed enrollment: {error}"))?;
    if !committed.status.success() {
        return Err(format!(
            "commit reviewed enrollment through the managed pre-commit lane: {}",
            String::from_utf8_lossy(&committed.stderr).trim()
        ));
    }
    repo.head_commit().map_err(|error| error.to_string())
}

pub(super) fn outputs_match(repo: &Path, changes: &[RepositoryTreeChange]) -> Result<bool, String> {
    for change in changes.iter().filter(|change| {
        change.action != crate::repository_upgrade::RepositoryTreeAction::Unchanged
    }) {
        let path = repo.join(&change.path);
        match &change.after_sha256 {
            Some(expected) => {
                let metadata = match std::fs::symlink_metadata(&path) {
                    Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                        metadata
                    }
                    Ok(_) => return Ok(false),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                    Err(error) => return Err(format!("inspect {}: {error}", change.path)),
                };
                let bytes = std::fs::read(&path)
                    .map_err(|error| format!("read {}: {error}", change.path))?;
                if sha256(&bytes) != *expected {
                    return Ok(false);
                }
                #[cfg(unix)]
                if let Some(expected_mode) = change.file_mode.as_deref() {
                    use std::os::unix::fs::PermissionsExt;
                    let actual = if metadata.permissions().mode() & 0o111 == 0 {
                        "100644"
                    } else {
                        "100755"
                    };
                    if actual != expected_mode {
                        return Ok(false);
                    }
                }
            }
            None if path.exists() => return Ok(false),
            None => {}
        }
    }
    Ok(true)
}
