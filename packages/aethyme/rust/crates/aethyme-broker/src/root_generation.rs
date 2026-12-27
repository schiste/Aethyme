//! Spawn-time generation markers for linked worktree roots.
//!
//! The marker is an xattr on the checkout root directory. A filesystem inode
//! number can be reused after a checkout is removed; this value distinguishes
//! a later directory at the same path even when its device and inode match.
//! Only spawn initializes it. Cleanup and recovery only read it, so they never
//! grant ownership to a replacement checkout.

use std::path::Path;

mod initialize;
mod read;
mod support;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use initialize::initialize;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) use initialize::initialize;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use read::read_fd;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use read::read_path_with_identity;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) use read::read_path_with_identity;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use support::open_directory;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use support::sha256;
pub(crate) use support::valid_digest;

#[cfg(any(target_os = "linux", target_os = "macos"))]
const TOKEN_BYTES: usize = 32;

#[cfg(target_os = "linux")]
const XATTR_NAME: &std::ffi::CStr = c"user.aethyme.root-generation";

#[cfg(target_os = "macos")]
const XATTR_NAME: &std::ffi::CStr = c"com.aethyme.root-generation";

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::{initialize, read_fd, read_path_with_identity, valid_digest};
    use std::os::fd::AsRawFd;

    #[test]
    fn root_generation_is_create_once_and_changes_when_the_root_is_recreated() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("checkout");
        std::fs::create_dir(&root).unwrap();

        let generation = initialize(&root).expect("the test filesystem supports root xattrs");
        assert!(valid_digest(&generation));
        let directory = std::fs::File::open(&root).unwrap();
        assert_eq!(
            read_fd(directory.as_raw_fd()).as_deref(),
            Some(generation.as_str())
        );
        assert!(
            initialize(&root).is_none(),
            "initialization must not overwrite"
        );
        drop(directory);

        std::fs::remove_dir(&root).unwrap();
        std::fs::create_dir(&root).unwrap();
        assert!(read_path_with_identity(&root).is_none());
        let replacement = initialize(&root).expect("the replacement root supports xattrs");
        assert_ne!(replacement, generation);

        let link = temporary.path().join("checkout-link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert!(read_path_with_identity(&link).is_none());
    }
}
