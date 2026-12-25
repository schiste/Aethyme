//! What identifies an unchanged tree.

use super::*;

/// One entry of a tree as compared after a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Entry {
    Directory,
    File { bytes: u64, sha256: [u8; 32] },
    Link(PathBuf),
}

/// How a file looked when listed: a write, truncation, replacement or mode
/// change between two listings changes it (the status-change time moves on
/// every one of them).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    pub(super) bytes: u64,
    pub(super) modified_ns: i128,
    pub(super) changed_ns: i128,
    pub(super) inode: u64,
}

#[cfg(unix)]
pub(super) fn stamp(metadata: &fs::Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    Stamp {
        bytes: metadata.size(),
        modified_ns: i128::from(metadata.mtime()) * 1_000_000_000
            + i128::from(metadata.mtime_nsec()),
        changed_ns: i128::from(metadata.ctime()) * 1_000_000_000
            + i128::from(metadata.ctime_nsec()),
        inode: metadata.ino(),
    }
}

/// One file of a listed tree.
#[derive(Debug, Clone)]
pub(super) struct Listed {
    pub(super) relative: PathBuf,
    pub(super) stamp: Stamp,
}

/// What a listing records of one entry, to prove a tree unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Shape {
    Directory,
    File(Stamp),
    Link(PathBuf),
}

/// A tree's entries, never following a link: directories parents first.
#[derive(Debug, Default)]
pub(super) struct Listing {
    /// The wall clock when the listing began, in nanoseconds.
    pub(super) listed_at_ns: i128,
    pub(super) directories: Vec<(PathBuf, fs::Permissions)>,
    pub(super) links: Vec<(PathBuf, PathBuf)>,
    pub(super) files: Vec<Listed>,
}

impl Listing {
    pub(super) fn shape(&self) -> BTreeMap<PathBuf, Shape> {
        let mut shape = BTreeMap::new();
        for (relative, _) in &self.directories {
            shape.insert(relative.clone(), Shape::Directory);
        }
        for (relative, target) in &self.links {
            shape.insert(relative.clone(), Shape::Link(target.clone()));
        }
        for file in &self.files {
            shape.insert(file.relative.clone(), Shape::File(file.stamp));
        }
        shape
    }
}

#[cfg(not(unix))]
pub(super) fn stamp(metadata: &fs::Metadata) -> Stamp {
    let modified_ns = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos() as i128);
    Stamp {
        bytes: metadata.len(),
        modified_ns,
        changed_ns: 0,
        inode: 0,
    }
}
