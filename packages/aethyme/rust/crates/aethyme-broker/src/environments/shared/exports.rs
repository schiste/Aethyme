//! Recognising and removing exported source trees.

use super::{EXPORT_MARKER, SHARED_DIRECTORY, home, io};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Whether `directory` is an Aethyme-made shared export of `commit` under
/// `root`.
pub fn is_shared_export_of(root: &Path, directory: &Path, commit: &str) -> bool {
    let inside = directory
        .canonicalize()
        .ok()
        .zip(root.join(SHARED_DIRECTORY).canonicalize().ok())
        .is_some_and(|(directory, shared)| directory.starts_with(shared));
    inside
        && std::fs::read_to_string(directory.join(EXPORT_MARKER))
            .is_ok_and(|marker| marker.trim() == commit)
}

pub(super) fn export_for(root: &Path, repository: &str, name: &str, sha: &str) -> PathBuf {
    home(root, repository, name).join(&sha[..12.min(sha.len())])
}

/// An export directory is named by the first 12 hex digits of its commit.
pub(super) fn is_export_name(name: &str) -> bool {
    name.len() == 12 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `remove_dir_all`, retried: a process still exiting or Finder writing
/// `.DS_Store` can make one pass fail with "Directory not empty".
pub(super) fn remove_tree(path: &Path) -> io::Result<()> {
    let mut last = None;
    for delay in [0, 100, 500, 2000] {
        std::thread::sleep(Duration::from_millis(delay));
        match std::fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("not removed")))
}
