//! See the declaration in `git.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

mod lookups;
mod memory;
mod validity;

pub(super) use lookups::{common_dir_for, remember_common_dir, remember_root, root_for};
pub(super) use validity::environment_allows_memory;

use validity::{enabled, git_entry, with_memory};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// A main checkout's `.git` directory changes constantly as Git works, so it
/// is compared by identity alone; a worktree's `.git` file also by content.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct GitEntry {
    file_type: std::fs::FileType,
    identity: (u64, u64),
    file: Option<(Option<std::time::SystemTime>, u64)>,
}

#[derive(Default)]
pub(super) struct Memory {
    roots: HashMap<PathBuf, (PathBuf, GitEntry)>,
    common_dirs: HashMap<PathBuf, (PathBuf, GitEntry)>,
}

#[cfg(test)]
thread_local! {
    /// Lets one test use the memory without switching it on for the
    /// other tests that share its process.
    pub(super) static ENABLED_ON_THIS_THREAD: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::Memory;

    #[test]
    fn a_changed_or_removed_checkout_is_not_answered_from_memory() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("checkout");
        let nested = root.join("src");
        std::fs::create_dir_all(&nested).unwrap();
        let git_file = root.join(".git");
        let common = tmp.path().join("common");
        std::fs::create_dir(&common).unwrap();
        std::fs::write(&git_file, "gitdir: one\n").unwrap();

        let mut memory = Memory::default();
        memory.remember_root(&nested, &root);
        memory.remember_common_dir(&root, &common);
        assert_eq!(memory.root_for(&nested).as_deref(), Some(root.as_path()));
        assert_eq!(
            memory.common_dir_for(&root).as_deref(),
            Some(common.as_path())
        );

        std::fs::create_dir(nested.join(".git")).unwrap();
        assert_eq!(
            memory.root_for(&nested),
            None,
            "a repository appeared inside"
        );
        std::fs::remove_dir(nested.join(".git")).unwrap();

        std::fs::write(&git_file, "gitdir: a longer replacement\n").unwrap();
        assert_eq!(memory.root_for(&nested), None, "the checkout was replaced");
        assert_eq!(memory.common_dir_for(&root), None);

        memory.remember_common_dir(&root, &common);
        std::fs::remove_dir(&common).unwrap();
        assert_eq!(memory.common_dir_for(&root), None, "common dir removed");

        memory.remember_root(&nested, &root);
        std::fs::remove_file(&git_file).unwrap();
        assert_eq!(memory.root_for(&nested), None, "the checkout was removed");
    }
}
