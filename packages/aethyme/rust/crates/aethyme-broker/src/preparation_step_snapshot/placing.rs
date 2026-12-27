//! Placing and removing entries.

use super::*;

/// Clone `source` to a sibling temporary of `destination`, then rename it into
/// place, so a reader never sees a half-cloned output.
pub(super) fn place(source: &Path, destination: &Path) -> io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("output has no parent"))?;
    fs::create_dir_all(parent)?;
    let name = destination
        .file_name()
        .ok_or_else(|| io::Error::other("output has no name"))?;
    let temporary = parent.join(format!(
        ".aethyme-restore-{}-{}",
        unique_suffix(),
        name.to_string_lossy()
    ));
    let result = clone_tree(source, &temporary).and_then(|()| fs::rename(&temporary, destination));
    if result.is_err() {
        remove_best_effort(&temporary);
    }
    result
}

/// Cleanup of a temporary or pruned snapshot whose failure changes nothing:
/// a leftover is retried by the next write and never read as a snapshot.
pub(super) fn remove_best_effort(path: &Path) {
    let _ = remove_any(path);
}

pub(super) fn remove_any(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
