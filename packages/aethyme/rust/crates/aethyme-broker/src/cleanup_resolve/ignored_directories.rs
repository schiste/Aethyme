//! Ignored directories an archive preserves, within a budget.

use super::*;

/// Archives unknown ignored directories file by file on this thread until
/// dropped.
pub(crate) struct ArchiveIgnoredDirectoriesScope(pub(super) bool);

impl ArchiveIgnoredDirectoriesScope {
    pub(crate) fn enter() -> Self {
        Self(ARCHIVE_IGNORED_DIRECTORIES.with(|cell| cell.replace(true)))
    }
}

impl Drop for ArchiveIgnoredDirectoriesScope {
    fn drop(&mut self) {
        ARCHIVE_IGNORED_DIRECTORIES.with(|cell| cell.set(self.0));
    }
}

/// Files at most archived out of ignored directories nothing catalogues as
/// regenerable, per checkout.
const MAX_PRESERVED_IGNORED_DIRECTORY_FILES: usize = 20_000;

/// Bytes at most archived out of such directories, per checkout.
const MAX_PRESERVED_IGNORED_DIRECTORY_BYTES: u64 = 512 * 1024 * 1024;

/// Files and bytes taken from preserved ignored directories so far.
#[derive(Default)]
pub(super) struct PreservedDirectoryBudget {
    pub(super) files: usize,
    pub(super) bytes: u64,
}

/// Every regular file and link under the ignored directory `root` (relative
/// to `worktree`, no trailing slash), described for the archive, sorted by
/// path. Never follows a link; a special file, a non-UTF-8 name or more than
/// the per-checkout bounds refuses.
pub(super) fn preserved_ignored_directory_files(
    worktree: &Path,
    root: &str,
    deadline: Option<Instant>,
    budget: &mut PreservedDirectoryBudget,
) -> Result<Vec<ArchivedFile>, String> {
    let mut files = Vec::new();
    let mut pending = vec![(root.to_owned(), 0_usize)];
    while let Some((relative_dir, depth)) = pending.pop() {
        check_archive_deadline(deadline, "ignored directory inventory")?;
        if depth > MAX_WORKTREE_SPECIAL_SCAN_DEPTH {
            return Err(format!(
                "ignored directory {root}/ is nested deeper than {MAX_WORKTREE_SPECIAL_SCAN_DEPTH} levels"
            ));
        }
        let entries = std::fs::read_dir(worktree.join(&relative_dir))
            .map_err(|error| format!("cannot read ignored directory {relative_dir}/: {error}"))?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                format!("cannot read an entry of ignored directory {relative_dir}/: {error}")
            })?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| format!("ignored directory {relative_dir}/ holds a non-UTF-8 name"))?;
            let relative = format!("{relative_dir}/{name}");
            let file_type = entry
                .file_type()
                .map_err(|error| format!("cannot inspect ignored path {relative}: {error}"))?;
            if file_type.is_dir() {
                pending.push((relative, depth + 1));
                continue;
            }
            if !file_type.is_file() && !file_type.is_symlink() {
                return Err(format!(
                    "ignored path {relative} is a special file, which an archive cannot preserve"
                ));
            }
            budget.files += 1;
            if budget.files > MAX_PRESERVED_IGNORED_DIRECTORY_FILES {
                return Err(format!(
                    "ignored directories nothing catalogues as regenerable hold more than {MAX_PRESERVED_IGNORED_DIRECTORY_FILES} files; catalogue them under [cleanup] regenerable or remove them"
                ));
            }
            let length = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
            if file_type.is_file()
                && budget.bytes.saturating_add(length) > MAX_PRESERVED_IGNORED_DIRECTORY_BYTES
            {
                return Err(format!(
                    "ignored directories nothing catalogues as regenerable hold more than {} MiB; catalogue them under [cleanup] regenerable or remove them",
                    MAX_PRESERVED_IGNORED_DIRECTORY_BYTES / (1024 * 1024)
                ));
            }
            let full = worktree.join(&relative);
            let Some(file) = describe_untracked_until(&full, &relative, deadline)
                .map_err(|error| format!("cannot read ignored path {relative}: {error}"))?
            else {
                return Err(format!(
                    "ignored path {relative} is neither a regular file nor a symbolic link"
                ));
            };
            budget.bytes = budget.bytes.saturating_add(file.bytes);
            files.push(file);
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}
