//! The fence around canonical graph writes, at its edges.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use aethyme_graph_storage::write_guard::{BROKER_MANAGED_GRAPH_MARKER, ensure_graph_write_target};
use aethyme_graph_storage::{ensure_isolated_graph_write, mark_broker_managed_graph};

fn root() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    (temp, root)
}

fn refused(result: std::io::Result<()>, reason: &str) {
    let error = result.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{error}");
    assert!(error.to_string().contains(reason), "{error}");
}

#[test]
fn a_marker_that_is_not_a_regular_file_is_refused_not_trusted() {
    let (_temp, root) = root();
    fs::create_dir(root.join(BROKER_MANAGED_GRAPH_MARKER)).unwrap();
    refused(
        mark_broker_managed_graph(&root),
        "managed-graph marker is not a regular file",
    );
    assert!(mark_broker_managed_graph(&root.join("absent")).is_err());
}

#[test]
fn a_target_must_stay_inside_the_repository_in_plain_components() {
    let (_temp, root) = root();
    ensure_graph_write_target(&root, &root.join(".aethyme/graph/a.bin")).unwrap();
    refused(
        ensure_graph_write_target(&root, &root.join("../elsewhere")),
        "non-normal component",
    );
    refused(
        ensure_graph_write_target(&root, std::path::Path::new("/elsewhere")),
        "output escapes repository",
    );
    let mut deep = root.clone();
    deep.extend(std::iter::repeat_n("d", 1025));
    refused(
        ensure_graph_write_target(&root, &deep),
        "output path exceeds component budget",
    );
    fs::write(root.join("file"), b"").unwrap();
    refused(
        ensure_graph_write_target(&root, &root.join("file/below")),
        "link or unsupported file",
    );
    let long = root.join("x".repeat(4096));
    let error = ensure_graph_write_target(&root, &long).unwrap_err();
    assert_ne!(error.kind(), ErrorKind::PermissionDenied, "{error}");
}

#[cfg(unix)]
#[test]
fn an_uninspectable_git_entry_stops_the_write() {
    use std::os::unix::fs::PermissionsExt;
    let (_temp, root) = root();
    let git = root.join(".git");
    fs::create_dir(&git).unwrap();
    let set = |mode| fs::set_permissions(&git, fs::Permissions::from_mode(mode)).unwrap();
    set(0o000);
    let privileged = fs::read_dir(&git).is_ok();
    let result = ensure_isolated_graph_write(&root);
    set(0o700);
    if !privileged {
        assert!(result.is_err());
    }
}

#[test]
fn a_repository_nested_beyond_the_ancestry_budget_is_refused() {
    let (_temp, root) = root();
    let mut deep = root.clone();
    deep.extend(std::iter::repeat_n("d", 256));
    fs::create_dir_all(&deep).unwrap();
    refused(
        ensure_isolated_graph_write(&deep),
        "repository ancestry exceeds component budget",
    );
}

#[cfg(unix)]
#[test]
fn a_marker_that_cannot_be_created_is_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let (_temp, root) = root();
    let set = |mode| fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
    set(0o500);
    let privileged = fs::write(root.join("probe"), b"").is_ok();
    let result = mark_broker_managed_graph(&root);
    set(0o700);
    if !privileged {
        assert!(result.is_err());
        assert!(!root.join(BROKER_MANAGED_GRAPH_MARKER).exists());
    }
}
