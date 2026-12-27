//! Inspecting and preparing an archive root.

use super::*;

/// Validate the configured archive path without following a symlink at the
/// owned storage anchor, archive parent, or repository-specific root. The
/// canonical paths must retain the exact expected parent chain.
#[derive(Debug)]
pub(super) struct ArchiveRootError {
    pub(super) path: PathBuf,
    pub(super) reason: String,
}

pub(super) fn inspect_archive_root(path: &Path) -> Result<Option<PathBuf>, ArchiveRootError> {
    let parent = path.parent().ok_or_else(|| ArchiveRootError {
        path: path.to_path_buf(),
        reason: "archive root has no parent directory".into(),
    })?;
    let anchor = parent.parent().ok_or_else(|| ArchiveRootError {
        path: path.to_path_buf(),
        reason: "archive root has no owned storage anchor".into(),
    })?;

    for (label, component) in [
        ("archive storage anchor", anchor),
        ("archive parent", parent),
        ("archive root", path),
    ] {
        match std::fs::symlink_metadata(component) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(ArchiveRootError {
                    path: component.to_path_buf(),
                    reason: format!("{label} is not a real directory"),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(ArchiveRootError {
                    path: component.to_path_buf(),
                    reason: format!("cannot inspect {label}: {error}"),
                });
            }
        }
    }

    let canonical_anchor = std::fs::canonicalize(anchor).map_err(|error| ArchiveRootError {
        path: anchor.to_path_buf(),
        reason: format!("cannot resolve archive storage anchor: {error}"),
    })?;
    let canonical_parent = std::fs::canonicalize(parent).map_err(|error| ArchiveRootError {
        path: parent.to_path_buf(),
        reason: format!("cannot resolve archive parent: {error}"),
    })?;
    let canonical_root = std::fs::canonicalize(path).map_err(|error| ArchiveRootError {
        path: path.to_path_buf(),
        reason: format!("cannot resolve archive root: {error}"),
    })?;
    if canonical_parent.parent() != Some(canonical_anchor.as_path())
        || canonical_root.parent() != Some(canonical_parent.as_path())
    {
        return Err(ArchiveRootError {
            path: path.to_path_buf(),
            reason: "archive root does not remain directly beneath its owned storage anchor".into(),
        });
    }
    Ok(Some(canonical_root))
}

/// Resolve the configured archive root once and reject a symlink at the
/// archive boundary before any payload write can follow it.
pub(super) fn prepare_archive_root(path: &Path) -> Result<PathBuf, String> {
    let parent = path
        .parent()
        .ok_or_else(|| "archive root has no parent directory".to_string())?;
    let anchor = parent
        .parent()
        .ok_or_else(|| "archive root has no owned storage anchor".to_string())?;
    match std::fs::symlink_metadata(path) {
        Ok(_) => {
            require_real_directory(anchor)?;
            require_real_directory(parent)?;
            require_real_directory(path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            require_real_directory(anchor)?;
            match std::fs::symlink_metadata(parent) {
                Ok(_) => require_real_directory(parent)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::create_dir(parent)
                        .map_err(|error| format!("cannot create archive parent: {error}"))?;
                    require_real_directory(parent)?;
                }
                Err(error) => {
                    return Err(format!("cannot inspect archive parent: {error}"));
                }
            }
            match std::fs::create_dir(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(format!("cannot create archive root: {error}"));
                }
            }
            require_real_directory(path)?;
        }
        Err(error) => return Err(format!("cannot inspect archive root: {error}")),
    }
    inspect_archive_root(path)
        .map_err(|error| error.reason)?
        .ok_or_else(|| "archive root disappeared during setup".into())
}
