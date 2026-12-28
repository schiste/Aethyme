//! Ignored directories that hold no files.

use super::*;

/// Only a real directory whose subtree holds nothing but directories is
/// empty: a file, a link (to a directory too) or a link as the root is
/// not.
#[test]
fn an_ignored_directory_holds_no_files_only_when_its_subtree_is_directories() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("empty/nested/deeper")).unwrap();
    std::fs::create_dir_all(root.join("bare")).unwrap();
    std::fs::create_dir_all(root.join("with_file/nested")).unwrap();
    std::fs::write(root.join("with_file/nested/data.txt"), "work\n").unwrap();
    std::fs::create_dir_all(root.join("with_link")).unwrap();
    std::os::unix::fs::symlink(root.join("bare"), root.join("with_link/to_bare")).unwrap();
    std::os::unix::fs::symlink(root.join("bare"), root.join("linked_root")).unwrap();
    std::fs::write(root.join("plain.log"), "log\n").unwrap();

    let walk = |relative: &str| {
        ignored_directory_holds_no_files(
            root,
            relative,
            &mut EmptyDirectoryWalkBudget::new(
                EMPTY_IGNORED_DIRECTORY_ENTRY_LIMIT,
                Instant::now() + Duration::from_secs(600),
            ),
        )
    };
    assert!(walk("empty/"));
    assert!(walk("bare"));
    assert!(!walk("with_file/"));
    assert!(!walk("with_link/"));
    assert!(!walk("linked_root"));
    assert!(!walk("plain.log"));
    assert!(!walk("missing/"));
}

/// A FIFO in the directory keeps it: a special node is not a directory.
#[test]
fn a_fifo_inside_an_ignored_directory_keeps_it() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("holder/nested")).unwrap();
    let fifo =
        std::ffi::CString::new(root.join("holder/nested/pipe").as_os_str().as_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path; mkfifo only creates the node.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let mut budget = EmptyDirectoryWalkBudget::new(
        EMPTY_IGNORED_DIRECTORY_ENTRY_LIMIT,
        Instant::now() + Duration::from_secs(600),
    );
    assert!(!ignored_directory_holds_no_files(
        root,
        "holder/",
        &mut budget
    ));
}

/// Past the entry budget, past the depth limit or past the deadline,
/// the walk answers "not empty" (keep).
#[test]
fn an_exhausted_walk_keeps_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in ["a", "b", "c", "d"] {
        std::fs::create_dir_all(root.join("wide").join(name)).unwrap();
    }
    let later = Instant::now() + Duration::from_secs(600);
    // The root, its four entries and the four entries' directories: 9.
    assert!(ignored_directory_holds_no_files(
        root,
        "wide",
        &mut EmptyDirectoryWalkBudget::new(9, later)
    ));
    assert!(!ignored_directory_holds_no_files(
        root,
        "wide",
        &mut EmptyDirectoryWalkBudget::new(8, later)
    ));

    let mut deep = root.join("deep");
    for _ in 0..=EMPTY_IGNORED_DIRECTORY_DEPTH_LIMIT + 1 {
        deep.push("d");
    }
    std::fs::create_dir_all(&deep).unwrap();
    assert!(!ignored_directory_holds_no_files(
        root,
        "deep",
        &mut EmptyDirectoryWalkBudget::new(usize::MAX, later)
    ));

    assert!(!ignored_directory_holds_no_files(
        root,
        "wide",
        &mut EmptyDirectoryWalkBudget::new(usize::MAX, Instant::now())
    ));
}

/// One budget is shared by every root of a re-check: what one walk
/// spent is gone for the next.
#[test]
fn the_walk_budget_is_shared_across_roots() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("first/x")).unwrap();
    std::fs::create_dir_all(root.join("second/y")).unwrap();
    // Each root alone costs 3: itself, its entry, that entry's directory.
    let mut budget = EmptyDirectoryWalkBudget::new(5, Instant::now() + Duration::from_secs(600));
    assert!(ignored_directory_holds_no_files(root, "first", &mut budget));
    assert!(!ignored_directory_holds_no_files(
        root,
        "second",
        &mut budget
    ));
}
