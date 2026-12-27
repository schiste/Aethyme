//! Descriptor-relative deletion for broker-reviewed cache trees.
//!
//! Path-based recursive deletion has a check/use gap: an entry can be a
//! directory when inspected and a symlink by the time recursion opens it.
//! This module pins the tree root and performs every walk and unlink relative
//! to retained directory descriptors. Platforms without the required
//! no-follow descriptor operations fail closed. These checks stop symlink
//! redirection, but do not lock the filesystem namespace against arbitrary
//! concurrent renames; callers must use them under the broker's cooperative
//! writer and closed-worktree rules.

use std::io;
use std::path::Path;
use std::time::Instant;

mod condemned_removal;
mod entry_removal;
mod pinned_open;
mod types;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
mod witness_removal;

#[cfg(test)]
pub(crate) use condemned_removal::remove_condemned_tree_with_progress;
pub(crate) use condemned_removal::{
    remove_condemned_tree, remove_condemned_tree_with_progress_and_guard,
    remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use types::PinnedTreeRemoval;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) use types::PinnedTreeRemoval;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use types::unsupported_platform;
pub(crate) use types::{
    LISTED_TYPE_BINDING_CHECK_EVERY, LISTED_TYPE_BINDING_CHECK_INTERVAL, TreeObjectIdentity,
    TreeRemoval, TreeRemovalError,
};

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod observed_file_byte_tests {
    use super::{
        PinnedTreeRemoval, TreeRemoval,
        remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard,
    };
    use std::os::unix::fs::symlink;

    #[test]
    fn removal_counts_regular_file_names_without_following_symlinks() {
        let owner = tempfile::tempdir().unwrap();
        let parent = owner.path().canonicalize().unwrap();
        let root = parent.join("tree");
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("file"), b"abc").unwrap();
        std::fs::hard_link(root.join("file"), root.join("second-name")).unwrap();
        std::fs::write(root.join("nested/file"), b"defg").unwrap();
        std::fs::write(root.join("witness"), b"ok").unwrap();
        let outside = parent.join("outside");
        std::fs::write(&outside, b"must remain").unwrap();
        symlink(&outside, root.join("link")).unwrap();
        let mut guard_calls = 0usize;
        let (outcome, entries, bytes) =
            remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard(
                &root,
                Some("witness"),
                None,
                || {
                    guard_calls += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(outcome, TreeRemoval::Complete);
        assert!(entries > 0);
        assert!(guard_calls > 0, "the pre-mutation guard must be preserved");
        assert_eq!(
            bytes, 12,
            "3 + 3 + 4 + 2 logical bytes, not physical allocation"
        );
        assert!(!root.exists());
        assert_eq!(std::fs::read(outside).unwrap(), b"must remain");
    }

    #[test]
    fn interrupted_count_preserves_existing_deadline_behavior() {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().canonicalize().unwrap().join("tree");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("file"), b"12345").unwrap();
        let (outcome, bytes) = PinnedTreeRemoval::open(&root)
            .unwrap()
            .remove_with_observed_file_bytes(None, Some(std::time::Instant::now()))
            .unwrap();
        assert_eq!(outcome, TreeRemoval::Interrupted);
        assert_eq!(bytes, 5);
        assert!(root.is_dir());
    }
}
