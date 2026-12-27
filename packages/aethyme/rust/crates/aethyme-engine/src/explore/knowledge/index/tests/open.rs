//! Where the disposable postings may live, and what is refused there.
use super::super::*;
use crate::knowledge_service::test_support::*;
use std::os::unix::fs::PermissionsExt;

const TEST: &str = concat!(
    module_path!(),
    "::the_index_is_private_and_shared_by_linked_checkouts"
);

fn open(root: &Path) -> Option<std::path::PathBuf> {
    let mut stats = Stats::default();
    let db = cache::open(root, Instant::now() + Duration::from_secs(2), &mut stats)?;
    db.path().map(std::path::PathBuf::from)
}

#[test]
fn the_index_is_private_and_shared_by_linked_checkouts() {
    let cache_dir = tempfile::tempdir().unwrap();
    let cache_name = cache_dir.path().canonicalize().unwrap();
    if !isolated(
        TEST,
        &[("AETHYME_HOST_CACHE_DIR", cache_name.to_str().unwrap())],
    ) {
        return;
    }
    let cache = std::path::PathBuf::from(std::env::var_os("AETHYME_HOST_CACHE_DIR").unwrap());
    let (dir, root) = repo(&[("a.md", "a\n")]);
    let file = open(&root).unwrap();
    let held = cache.join("knowledge-docs-v4");
    assert_eq!(file.parent(), Some(held.as_path()));
    assert_eq!(held.metadata().unwrap().permissions().mode() & 0o777, 0o700);

    let linked = dir.path().canonicalize().unwrap().join("linked");
    git(&root, &["worktree", "add", "-q", linked.to_str().unwrap()]);
    assert_eq!(open(&linked), Some(file.clone()));
    let plain = dir.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    assert_ne!(open(&plain).unwrap(), file);
    let broken = dir.path().join("broken");
    write(&broken, ".git", "gitdir: nowhere");
    assert_eq!(open(&broken), None);
    // A cache under the checkout would be indexed with it.
    assert_eq!(open(cache.parent().unwrap()), None);

    // A second name for the database, then a readable directory.
    let twin = held.join("twin");
    std::fs::hard_link(&file, &twin).unwrap();
    assert_eq!(open(&root), None);
    std::fs::remove_file(&twin).unwrap();
    assert!(open(&root).is_some());
    std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(open(&root), None);
}
