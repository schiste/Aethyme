//! Lock files a purge must leave in place.

use super::*;

/// Recognize only empty, unlocked capture-control files. The archive and
/// response barriers exclude active capture entry points while this inventory
/// is prepared; control paths remain as unmanaged residuals and are never
/// removed by purge.
pub(super) fn capture_lock_control_paths(project_dir: &Path) -> Result<Option<Vec<String>>, ()> {
    let root = project_dir.join("spool/capture");
    let before = match fs::symlink_metadata(&root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if before.file_type().is_symlink() || !before.is_dir() {
        return Err(());
    }

    let mut entries = fs::read_dir(&root)
        .map_err(|_| ())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ())?;
    entries.sort_by_key(|entry| entry.file_name());

    let mut paths = vec!["spool/capture".to_owned()];
    for entry in entries {
        let name = entry.file_name().into_string().map_err(|_| ())?;
        let operation = name.strip_suffix(".lock").ok_or(())?;
        crate::collaboration_capture::OperationId::parse(operation).map_err(|_| ())?;
        let path = root.join(&name);
        if !empty_unheld_control_lock(&path)? {
            return Err(());
        }
        paths.push(format!("spool/capture/{name}"));
    }

    let after = fs::symlink_metadata(&root).map_err(|_| ())?;
    if after.file_type().is_symlink() || !after.is_dir() {
        return Err(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if after.dev() != before.dev() || after.ino() != before.ino() {
            return Err(());
        }
    }
    Ok(Some(paths))
}

/// The notice-ingress lock lives directly under spool. Validate the parent
/// before examining the fixed child so a symlinked spool root is never followed.
pub(super) fn capture_notice_ingress_lock_control_path(project_dir: &Path) -> Result<bool, ()> {
    let spool = project_dir.join("spool");
    let before = match fs::symlink_metadata(&spool) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(()),
    };
    if before.file_type().is_symlink() || !before.is_dir() {
        return Err(());
    }
    let recognized =
        empty_unheld_control_lock(&project_dir.join(CAPTURE_NOTICE_INGRESS_LOCK_PATH))?;
    let after = fs::symlink_metadata(&spool).map_err(|_| ())?;
    if after.file_type().is_symlink() || !after.is_dir() {
        return Err(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if after.dev() != before.dev() || after.ino() != before.ino() {
            return Err(());
        }
    }
    Ok(recognized)
}

pub(super) fn is_directory_item(relative_path: &str) -> bool {
    relative_path.ends_with('/')
}

pub(super) fn is_managed_copy_tree_item(relative_path: &str) -> bool {
    relative_path.starts_with("generations/") || relative_path.starts_with("import-rehearsals/")
}
