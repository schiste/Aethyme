//! Writing only the file a patch names: no symlink as the last component
//! and, with a repository root, nothing outside it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Where `file_path` is read and written: `None` when it must be refused.
///
/// With a root, the parent directory is resolved and has to lie inside the
/// resolved root, and the resolved path is what gets opened.
pub(super) fn resolve(root: Option<&Path>, file_path: &Path) -> Option<PathBuf> {
    let mut target = match root {
        Some(root) => root.join(file_path),
        None => file_path.to_path_buf(),
    };
    if let Some(root) = root {
        let parent = fs::canonicalize(target.parent()?).ok()?;
        if !parent.starts_with(fs::canonicalize(root).ok()?) {
            return None;
        }
        target = parent.join(target.file_name()?);
    }
    let is_symlink = fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_symlink());
    (!is_symlink).then_some(target)
}

/// Opens `target`, failing on Unix if it has become a symlink since
/// [`resolve`] accepted it.
fn open(target: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(options, libc::O_NOFOLLOW);
    options.open(target)
}

pub(super) fn read(target: &Path) -> io::Result<String> {
    let mut content = String::new();
    open(target, OpenOptions::new().read(true))?.read_to_string(&mut content)?;
    Ok(content)
}

pub(super) fn write(target: &Path, content: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    open(target, &mut options)?.write_all(content.as_bytes())
}
