//! Which host archives to move, and preparing the destination.

use super::*;

/// Archive ids (`<key>/<archive>`) in host state, in name order: complete
/// names only (no partial, staging, marker or dot-named entry).
pub(super) fn host_archive_ids(source_root: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    for key in super::super::read_names(source_root) {
        if key.starts_with('.') || key.starts_with(super::super::check::STAGED_DELETION_PREFIX) {
            continue;
        }
        let key_path = source_root.join(&key);
        if !fs::symlink_metadata(&key_path)
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
        {
            continue;
        }
        for name in super::super::read_names(&key_path) {
            if name.ends_with(super::super::KEEP_SUFFIX)
                || name.ends_with(super::super::DISMISS_SUFFIX)
            {
                continue;
            }
            ids.push(format!("{key}/{name}"));
        }
    }
    ids
}

/// Where a pass resumes in `ids` after `cursor`.
pub(super) fn resume_index(ids: &[String], cursor: Option<&str>) -> usize {
    let Some(cursor) = cursor else {
        return 0;
    };
    ids.iter().position(|id| id.as_str() > cursor).unwrap_or(0)
}

/// A private directory, created when absent; never through a link.
pub(super) fn ensure_private_directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(io::Error::other(format!(
            "{} is not a real directory",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(path)?;
            crate::host_state::protect_host_state_path(path, true)?;
            // The new entry is durable before anything is placed in it.
            match path.parent() {
                Some(parent) => sync_directory(parent),
                None => Ok(()),
            }
        }
        Err(error) => Err(error),
    }
}

pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.sync_all()
}
