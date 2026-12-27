//! Reading and writing local targets.

use super::*;

pub(in crate::local) fn write_local_target(
    repo: &Path,
    relative: &str,
    content: &str,
    force: bool,
    executable: bool,
) -> Result<LocalAction, String> {
    let path = repo.join(relative);
    ensure_no_symlink_in_path(repo, &path)?;
    let existing = read_optional(&path)?;
    let action = if existing.as_deref() == Some(content) {
        "unchanged"
    } else if path.exists() {
        if !force {
            return Err(format!(
                "refusing to overwrite local artifact {relative}; rerun with --force"
            ));
        }
        write_file(&path, content)?;
        "updated"
    } else {
        write_file(&path, content)?;
        "created"
    };
    if executable {
        ensure_executable(&path)?;
    }
    Ok(LocalAction {
        path: relative.to_string(),
        action,
    })
}

pub(in crate::local) fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

pub(in crate::local) fn write_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    std::fs::write(path, content).map_err(|error| format!("{}: {error}", path.display()))
}

fn ensure_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::symlink_metadata(path)
            .map_err(|error| format!("{}: {error}", path.display()))?
            .permissions();
        permissions.set_mode(permissions.mode() | 0o111);
        std::fs::set_permissions(path, permissions)
            .map_err(|error| format!("{}: {error}", path.display()))
    }
    #[cfg(not(unix))]
    {
        // Still require the generated file to exist; Windows has no Unix mode
        // bit to set.
        std::fs::symlink_metadata(path)
            .map(|_| ())
            .map_err(|error| format!("{}: {error}", path.display()))
    }
}
