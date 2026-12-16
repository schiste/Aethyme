//! Walking a directory tree for the project lanes: regular files and
//! symbolic links only, never following a link, always in a stable order.

use std::path::{Path, PathBuf};

/// Every file and symlink under `dir`, depth first, children sorted by name.
/// `skip` is asked for each directory entry's path relative to `root` and
/// prunes it (and everything below it) when it answers true. Unreadable
/// directories are an error: a partial walk would hide a change.
pub(super) fn files_under(
    root: &Path,
    dir: &Path,
    skip: &dyn Fn(&Path) -> bool,
    out: &mut Vec<PathBuf>,
) -> std::io::Result<()> {
    let mut entries = std::fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if path.strip_prefix(root).is_ok_and(skip) {
            continue;
        }
        if entry.file_type()?.is_dir() {
            files_under(root, &path, skip, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}
