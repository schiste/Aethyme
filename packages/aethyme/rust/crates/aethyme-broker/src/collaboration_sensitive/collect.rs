//! Collecting files and managed copies.

use super::*;

pub(super) fn collect_tree(
    store: &CollaborationStore,
    relative: &Path,
    files: &mut Vec<FileItem>,
    unknown: &mut Vec<String>,
) -> Result<(), SensitiveError> {
    let root = store.project_dir();
    let path = root.join(relative);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        unknown.push(relative.to_string_lossy().into_owned());
        return Ok(());
    }
    if metadata.is_dir() {
        let mut entries = fs::read_dir(&path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let child = relative.join(entry.file_name());
            collect_tree(store, &child, files, unknown)?;
        }
        return Ok(());
    }
    if metadata.is_file() {
        let Some(relative_path) = relative.to_str().map(str::to_owned) else {
            unknown.push(relative.to_string_lossy().into_owned());
            return Ok(());
        };
        let (sha256, bytes) = hash_file(&path)?;
        files.push(FileItem {
            relative_path,
            sha256,
            bytes,
        });
    } else {
        unknown.push(relative.to_string_lossy().into_owned());
    }
    Ok(())
}

pub(super) fn managed_copy_directory_digest(relative_path: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"aethyme-local-sensitive-managed-copy-directory-v1\0");
    hash.update(relative_path.as_bytes());
    format!("sha256:{:x}", hash.finalize())
}

/// Inventory generation and import trees with their exact directory shape as
/// well as file bytes. Their Git metadata contains empty directories, which
/// cannot be safely removed from a file-only inventory.
pub(super) fn collect_managed_copy_tree(
    store: &CollaborationStore,
    relative: &Path,
    files: &mut Vec<FileItem>,
    unknown: &mut Vec<String>,
) -> Result<(), SensitiveError> {
    let path = store.project_dir().join(relative);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        unknown.push(relative.to_string_lossy().into_owned());
        return Ok(());
    }
    if metadata.is_dir() {
        let Some(relative_path) = directory_item_path(relative) else {
            unknown.push(relative.to_string_lossy().into_owned());
            return Ok(());
        };
        files.push(FileItem {
            sha256: managed_copy_directory_digest(&relative_path),
            relative_path,
            bytes: 0,
        });
        let mut entries = fs::read_dir(&path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            collect_managed_copy_tree(store, &relative.join(entry.file_name()), files, unknown)?;
        }
        return Ok(());
    }
    if metadata.is_file() {
        let Some(relative_path) = relative.to_str().map(str::to_owned) else {
            unknown.push(relative.to_string_lossy().into_owned());
            return Ok(());
        };
        let (sha256, bytes) = hash_file(&path)?;
        files.push(FileItem {
            relative_path,
            sha256,
            bytes,
        });
    } else {
        unknown.push(relative.to_string_lossy().into_owned());
    }
    Ok(())
}

/// Prove that a known capture-control path is an empty, regular, unlocked
/// file whose identity stayed stable while it was opened and checked.
pub(super) fn empty_unheld_control_lock(path: &Path) -> Result<bool, ()> {
    let before = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(()),
    };
    if before.file_type().is_symlink() || !before.file_type().is_file() || before.len() != 0 {
        return Err(());
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    {
        // This profile cannot prove that opening a child will not follow a
        // concurrently substituted link, so preserve the path as unknown.
        return Err(());
    }
    let file = options.open(path).map_err(|_| ())?;
    let opened = file.metadata().map_err(|_| ())?;
    if !opened.is_file() || opened.len() != 0 {
        return Err(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != before.dev() || opened.ino() != before.ino() {
            return Err(());
        }
    }
    let Some(_unlocked) = crate::file_lock::ExclusiveFileLock::try_acquire(file).map_err(|_| ())?
    else {
        return Err(());
    };
    let after = fs::symlink_metadata(path).map_err(|_| ())?;
    if after.file_type().is_symlink() || !after.file_type().is_file() || after.len() != 0 {
        return Err(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if after.dev() != opened.dev() || after.ino() != opened.ino() {
            return Err(());
        }
    }
    Ok(true)
}
