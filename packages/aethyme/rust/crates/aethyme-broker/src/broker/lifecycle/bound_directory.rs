//! The filesystem identity of a bound directory.

use super::*;

impl BoundDirectoryIdentity {
    /// The same path, inode and owner, whatever device number this mount has.
    pub(super) fn same_object_ignoring_device(&self, current: &Self) -> bool {
        self.canonical_path == current.canonical_path
            && self.inode == current.inode
            && self.uid == current.uid
    }
}

pub(super) fn bound_directory_identity(path: &Path) -> Result<BoundDirectoryIdentity, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("path is not a real directory".into());
    }
    let canonical_path = path.canonicalize().map_err(|error| error.to_string())?;
    if canonical_path != path {
        return Err("path is not its canonical directory name".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(BoundDirectoryIdentity {
            canonical_path,
            device: metadata.dev(),
            inode: metadata.ino(),
            uid: metadata.uid(),
        })
    }
    #[cfg(not(unix))]
    {
        Err(format!(
            "this platform cannot verify the persisted directory identity for {}",
            canonical_path.display()
        ))
    }
}

pub(super) fn require_bound_directory_identity(
    path: &Path,
    expected: &BoundDirectoryIdentity,
) -> Result<(), String> {
    if &bound_directory_identity(path)? == expected {
        Ok(())
    } else {
        Err("directory identity changed at the reserved path".into())
    }
}
