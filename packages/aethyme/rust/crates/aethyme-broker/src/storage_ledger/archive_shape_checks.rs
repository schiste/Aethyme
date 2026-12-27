//! Telling an archive, and what does not belong beside one, by its name and contents.

use super::*;

/// Whether `name` is a keep or dismissal marker written beside an archive.
pub(super) fn is_archive_marker_name(name: &str) -> bool {
    name.ends_with(KEEP_SUFFIX) || name.ends_with(DISMISS_SUFFIX)
}

/// Files and directories only a recovery archive writer puts in an archive
/// directory. A directory holding any of them is an archive, even with its
/// manifest deleted, replaced or damaged.
const ARCHIVE_PARTS: [&str; 8] = [
    "manifest.json",
    "commits.bundle",
    "staged.patch",
    "unstaged.patch",
    "README.md",
    "retirement.json",
    "untracked",
    "ignored",
];

/// Whether `<group>/<name>` under a recovery-archive directory has a
/// recovery archive's shape: a real directory holding any of
/// [`ARCHIVE_PARTS`] (a damaged archive without a readable manifest still
/// counts, and is never removable), or an archive still being written
/// ([`is_partial_archive_name`]). A stray file (`.DS_Store`) or a directory
/// with none of them (an old deploy rollout backup) is not.
pub(crate) fn is_archive_shaped(path: &Path, name: &str) -> bool {
    is_partial_archive_name(name)
        || (fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
            && ARCHIVE_PARTS
                .iter()
                .any(|part| fs::symlink_metadata(path.join(part)).is_ok()))
}

/// Entries under a recovery-archive directory that are not archives: plain
/// files or links at its top level and `<group>/<name>` entries without an
/// archive's shape ([`is_archive_shaped`]). Keep and dismissal markers are
/// not counted. They are excluded from the archive listing and accounting.
pub fn foreign_archive_entries(path: &Path) -> Vec<String> {
    let mut foreign = Vec::new();
    for group in read_names(path) {
        let group_path = path.join(&group);
        if !fs::symlink_metadata(&group_path).is_ok_and(|metadata| metadata.is_dir()) {
            foreign.push(group);
            continue;
        }
        for name in read_names(&group_path) {
            if !is_archive_marker_name(&name) && !is_archive_shaped(&group_path.join(&name), &name)
            {
                foreign.push(format!("{group}/{name}"));
            }
        }
    }
    foreign
}

/// Whether `name` is an archive still being written (a partial operation
/// archive, or a recovery archive's staging directory): never an archive,
/// never expired by age. Its writer, or the retirement lane's sweep, removes it.
pub fn is_partial_archive_name(name: &str) -> bool {
    name.starts_with(".partial-") || name.ends_with(".partial")
}
