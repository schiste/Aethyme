use super::*;

fn r(start: u32, end: u32) -> LineRange {
    LineRange { start, end }
}

fn one(patch: &str) -> PatchFile {
    let parsed = parse_patch(patch).unwrap();
    assert_eq!(parsed.files.len(), 1, "{parsed:?}");
    parsed.files.into_iter().next().unwrap()
}

#[test]
fn modified_file_with_multiple_hunks() {
    let file = one(
        "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -3,2 +3,3 @@ fn x\n ctx\n-old\n+new\n+more\n@@ -20 +21 @@\n-x\n+y\n",
    );
    assert_eq!(file.path, "src/a.rs");
    assert_eq!(file.change, PatchChange::Modified);
    assert_eq!(file.old_ranges, vec![r(3, 4), r(20, 20)]);
    assert_eq!(file.new_ranges, vec![r(3, 5), r(21, 21)]);
    assert!(!file.whole_file);
}

#[test]
fn pure_insertion_and_deletion_mark_the_boundary() {
    let file = one(
        "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -5,0 +6,2 @@\n+a\n+b\n@@ -9,2 +10,0 @@\n-c\n-d\n",
    );
    assert_eq!(file.old_ranges, vec![r(5, 6), r(9, 10)]);
    assert_eq!(file.new_ranges, vec![r(6, 7), r(10, 11)]);
    let top = one("--- a/a.rs\n+++ b/a.rs\n@@ -0,0 +1 @@\n+x\n");
    assert_eq!(top.old_ranges, vec![r(1, 1)]);
}

#[test]
fn rename_uses_new_path_and_old_base_path() {
    let file = one(
        "diff --git a/old/x.rs b/new/x.rs\nsimilarity index 90%\nrename from old/x.rs\nrename to new/x.rs\n--- a/old/x.rs\n+++ b/new/x.rs\n@@ -1 +1 @@\n-a\n+b\n",
    );
    assert_eq!(file.path, "new/x.rs");
    assert_eq!(file.base_path.as_deref(), Some("old/x.rs"));
    assert_eq!(file.change, PatchChange::Renamed);
    assert!(file.whole_file);
}

#[test]
fn pure_rename_without_hunks() {
    let file =
        one("diff --git a/a.rs b/b.rs\nsimilarity index 100%\nrename from a.rs\nrename to b.rs\n");
    assert_eq!(
        (file.path.as_str(), file.base_path.as_deref()),
        ("b.rs", Some("a.rs"))
    );
    assert!(file.whole_file);
}

#[test]
fn new_file_has_no_base() {
    let file = one(
        "diff --git a/n.rs b/n.rs\nnew file mode 100644\n--- /dev/null\n+++ b/n.rs\n@@ -0,0 +1,2 @@\n+a\n+b\n",
    );
    assert_eq!(file.change, PatchChange::Added);
    assert_eq!(file.base_path, None);
    assert!(!file.whole_file);
    assert_eq!(file.new_ranges, vec![r(1, 2)]);
}

#[test]
fn deleted_file_is_whole_file_under_old_path() {
    let file = one(
        "diff --git a/d.rs b/d.rs\ndeleted file mode 100644\n--- a/d.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n",
    );
    assert_eq!(file.change, PatchChange::Deleted);
    assert_eq!(file.path, "d.rs");
    assert!(file.whole_file);
}

#[test]
fn binary_marker_is_whole_file_for_existing_files() {
    let file = one(
        "diff --git a/i.png b/i.png\nindex 1..2 100644\nBinary files a/i.png and b/i.png differ\n",
    );
    assert_eq!(file.path, "i.png");
    assert!(file.whole_file);
    assert!(file.old_ranges.is_empty());
}

#[test]
fn no_newline_marker_and_crlf_are_tolerated() {
    let file = one(
        "diff --git a/a.rs b/a.rs\r\n--- a/a.rs\r\n+++ b/a.rs\r\n@@ -1,2 +1,2 @@\r\n-a\r\n\\ No newline at end of file\r\n+b\r\n\\ No newline at end of file\r\n c\r\n",
    );
    assert_eq!(file.path, "a.rs");
    assert_eq!(file.old_ranges, vec![r(1, 2)]);
}

#[test]
fn body_lines_that_look_like_headers_are_inert() {
    let parsed = parse_patch("diff --git a/a.md b/a.md\n--- a/a.md\n+++ b/a.md\n@@ -1,2 +1,2 @@\n--- a/not-a-file\n+++ b/not-a-file\n").unwrap();
    assert_eq!(parsed.files.len(), 1);
    assert_eq!(parsed.files[0].path, "a.md");
}

#[test]
fn plain_unified_diff_without_git_header() {
    let parsed = parse_patch("--- a/x.rs\t2020\n+++ b/x.rs\t2021\n@@ -1 +1 @@\n-a\n+b\n--- a/y.rs\n+++ b/y.rs\n@@ -2 +2 @@\n-a\n+b\n").unwrap();
    let paths: Vec<_> = parsed.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["x.rs", "y.rs"]);
    assert_eq!(parsed.hunks, 2);
}

#[test]
fn parse_diff_text_accepts_patch_and_keeps_path_lists() {
    let patch = "diff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\n";
    assert_eq!(parse_diff_text(patch).unwrap(), ["a.rs", "b.rs"]);
    assert_eq!(
        parse_diff_text("M\tsrc/a.rs\nsrc/b.rs").unwrap(),
        ["src/a.rs", "src/b.rs"]
    );
    assert_eq!(parse_diff_text("[\"x.rs\"]").unwrap(), ["x.rs"]);
}

#[test]
fn unsafe_path_and_bad_hunk_are_errors() {
    assert!(matches!(
        parse_patch("diff --git a/../x b/../x\n--- a/../x\n+++ b/../x\n@@ -1 +1 @@\n-a\n+b\n"),
        Err(GraphImpactContractError::UnsafePath { .. })
    ));
    assert!(matches!(
        parse_patch("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ nonsense @@\n"),
        Err(GraphImpactContractError::InvalidPatch { line: 4 })
    ));
}

#[test]
fn prefixes_are_stripped_only_when_consistent() {
    let git = one(
        "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-x\n+y\n",
    );
    assert_eq!(git.path, "src/a.rs");
    // `git diff --no-prefix`: a real top-level directory named `a` or `b`.
    let bare = one("diff --git a/x.rs a/x.rs\n--- a/x.rs\n+++ a/x.rs\n@@ -1 +1 @@\n-x\n+y\n");
    assert_eq!(bare.path, "a/x.rs");
    let headers_only = one("--- a/x.rs\n+++ a/x.rs\n@@ -1 +1 @@\n-x\n+y\n");
    assert_eq!(headers_only.path, "a/x.rs");
    let plain = one("--- src/x.rs\n+++ src/x.rs\n@@ -1 +1 @@\n-x\n+y\n");
    assert_eq!(plain.path, "src/x.rs");
    let added = one(
        "diff --git b/n.rs b/n.rs\nnew file mode 100644\n--- /dev/null\n+++ b/n.rs\n@@ -0,0 +1 @@\n+x\n",
    );
    assert_eq!(added.path, "b/n.rs");
    // Rename lines are never prefixed.
    let renamed = one("diff --git a/a/x.rs b/b/x.rs\nrename from a/x.rs\nrename to b/x.rs\n");
    assert_eq!(renamed.base_path.as_deref(), Some("a/x.rs"));
    assert_eq!(renamed.path, "b/x.rs");
}
