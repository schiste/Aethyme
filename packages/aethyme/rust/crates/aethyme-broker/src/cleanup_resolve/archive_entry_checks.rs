//! Entries under a root and uncommitted content.

use super::*;

/// The archive candidates directly under one configured archive root, in
/// name order. A root or entry that cannot be read is reported in
/// `unowned` and contributes no candidates.
pub(super) fn archive_entries_under(
    configured_root: &Path,
    unowned: &mut Vec<(PathBuf, String)>,
) -> Vec<PathBuf> {
    let root = match inspect_archive_root(configured_root) {
        Ok(Some(root)) => root,
        Ok(None) => return Vec::new(),
        Err(error) => {
            unowned.push((error.path, format!("unsafe archive root: {}", error.reason)));
            return Vec::new();
        }
    };
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) => {
            unowned.push((root, format!("cannot read archive root: {error}")));
            return Vec::new();
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                unowned.push((root, format!("cannot read archive entry: {error}")));
                return Vec::new();
            }
        };
        // The entry's type from the listing itself (no `lstat` per entry
        // where the file system reports types, as APFS does; the standard
        // library falls back to `lstat` where it does not): 2,390 `lstat`
        // calls were most of a 101 s and a 268 s listing on the busiest
        // repository. Like `lstat`, the listed type never follows a link.
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                unowned.push((root, format!("cannot inspect archive entry: {error}")));
                return Vec::new();
            }
        };
        if !file_type.is_file() || file_type.is_symlink() {
            paths.push(entry.path());
        }
    }
    paths.sort();
    paths
}

/// Whether an archive holds work no commit carries. A manifest without an
/// `ignored_files` list (schemas 2 to 4, written before ignored files were
/// archived) does not say what was ignored, so it counts as holding some:
/// such an archive is never called landed, as the storage worker judges it.
pub(crate) fn holds_uncommitted_content(
    staged_patch_bytes: u64,
    unstaged_patch_bytes: u64,
    untracked_files: &[ArchivedFile],
    ignored_files: Option<&[ArchivedFile]>,
) -> bool {
    staged_patch_bytes > 0
        || unstaged_patch_bytes > 0
        || !untracked_files.is_empty()
        || ignored_files.is_none_or(|files| !files.is_empty())
}

pub(super) fn require_real_directory(path: &Path) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!("{} is not a real directory", path.display()));
    }
    Ok(())
}
