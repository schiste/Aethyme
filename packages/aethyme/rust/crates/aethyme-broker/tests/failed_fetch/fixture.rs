//! A real repository whose default branch is one commit behind its local bare
//! remote, with `fetch.writeCommitGraph` on.

use std::path::{Path, PathBuf};
use std::process::Command;

use aethyme_broker::Broker;

use super::common;

pub fn git(cwd: &Path, args: &[&str]) -> std::process::Output {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

pub fn behind_repository(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    let remote = root.join("remote.git");
    let remote = remote.to_str().unwrap();
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-qm", "init"]);
    git(root, &["init", "--bare", "-q", remote]);
    git(&repo, &["remote", "add", "origin", remote]);
    git(&repo, &["push", "-q", "-u", "origin", "main"]);
    git(&repo, &["commit", "-qm", "ahead", "--allow-empty"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&repo, &["config", "fetch.writeCommitGraph", "true"]);
    repo
}

/// What a killed Git process leaves behind.
pub fn leave_commit_graph_lock(repo: &Path) {
    let graphs = repo.join(".git/objects/info/commit-graphs");
    std::fs::create_dir_all(&graphs).unwrap();
    std::fs::write(graphs.join("commit-graph-chain.lock"), "").unwrap();
}

/// A broker session in a linked worktree of `repo`.
#[allow(dead_code)]
pub fn session(root: &Path, repo: &Path) -> (Broker, i64, PathBuf) {
    let worktree = repo.join(".aethyme/worktrees/fetching");
    std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    let path = worktree.to_str().unwrap();
    git(
        repo,
        &["worktree", "add", "-q", "-b", "agent/fetching", path],
    );
    let mut broker = common::open_fixture_broker(repo, root)
        .unwrap()
        .into_broker();
    let id = broker.adopt(&worktree, None).unwrap().id;
    // Adopting refreshes the default branch: put the tracking ref behind again
    // so the fetch under test has a ref to move.
    git(repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    (broker, id, worktree)
}
