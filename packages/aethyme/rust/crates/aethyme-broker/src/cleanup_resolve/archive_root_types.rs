//! One archive root that was checked.

use super::*;

/// One directory recovery archives may be in, and the directory above it that
/// was there when it was resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckedArchiveRoot {
    pub(crate) path: PathBuf,
    pub(crate) anchor: PathBuf,
}

impl CheckedArchiveRoot {
    /// Whether a root that reads as not found holds nothing: each name from
    /// it up is plainly missing, until one is a directory, the anchor at the
    /// latest. A link that leads nowhere, an anchor that went away (its
    /// volume with it) and anything unreadable are not.
    pub(crate) fn plainly_absent(&self) -> bool {
        for path in self.path.ancestors() {
            match std::fs::symlink_metadata(path) {
                Ok(_) => return path != self.path && path.is_dir(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return false,
            }
            if path == self.anchor {
                return false;
            }
        }
        false
    }

    /// The root's listing; `None` when it plainly holds nothing.
    pub(crate) fn read(&self) -> std::io::Result<Option<std::fs::ReadDir>> {
        match std::fs::read_dir(&self.path) {
            Ok(listing) => Ok(Some(listing)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && self.plainly_absent() => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}
