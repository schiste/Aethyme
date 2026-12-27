//! Where the lane lock of a repository or volume is.

use super::*;

/// The retirement lane lock of the repository at `root` in `host_dir`.
pub(crate) fn retirement_lane_lock_path(host_dir: &Path, root: &Path) -> PathBuf {
    host_dir.join(format!("checkout-retirement-lane-{}.lock", lock_key(root)))
}

/// The volume `path` is on, as a lock name component (the device number;
/// `0` where it cannot be read).
#[cfg(unix)]
pub(in super::super) fn volume_key(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map_or(0, |metadata| metadata.dev())
}

/// No device number on this platform: one turn for every volume.
#[cfg(not(unix))]
pub(in super::super) fn volume_key(_path: &Path) -> u64 {
    0
}

impl Broker {
    /// This repository's retirement lane lock in `host_dir`.
    pub(crate) fn checkout_retirement_lane_lock_path(&self, host_dir: &Path) -> PathBuf {
        retirement_lane_lock_path(host_dir, self.main_root())
    }
}
