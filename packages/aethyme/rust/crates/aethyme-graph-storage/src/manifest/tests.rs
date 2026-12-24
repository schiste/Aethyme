use std::path::Path;
use std::process::Command;

use super::*;

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Aethyme Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Aethyme Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(output.status.success());
}

#[test]
fn source_digest_ignores_graph_outputs_but_tracks_repository_inputs() {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(repo.path().join("source.rs"), "fn one() {}\n").unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "source"]);
    let first = committed_source_tree_digest(repo.path(), "HEAD").unwrap();

    std::fs::create_dir_all(repo.path().join(".aethyme/graph")).unwrap();
    std::fs::write(repo.path().join(GRAPH_MANIFEST_RELPATH), "generated").unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "graph"]);
    assert_eq!(
        committed_source_tree_digest(repo.path(), "HEAD").unwrap(),
        first
    );

    std::fs::write(repo.path().join("source.rs"), "fn two() {}\n").unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "change source"]);
    assert_ne!(
        committed_source_tree_digest(repo.path(), "HEAD").unwrap(),
        first
    );
}
