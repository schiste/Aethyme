//! The staleness check run beside a search. It starts Git processes, so it
//! lives here and not among the unit tests: a process forked while a daemon
//! lock test holds a descriptor briefly keeps that lock.

use std::path::Path;
use std::process::Command;

use aethyme_engine::source_staleness::Probe;

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=F", "-c", "user.email=f@example.invalid"])
        .args(args)
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// Two refs on one newer commit are counted once, under the preferred name.
#[test]
fn a_probe_reports_the_gap_named_by_the_preferred_ref() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    for message in ["first", "second"] {
        git(root, &["commit", "-q", "--allow-empty", "-m", message]);
    }
    for reference in ["refs/remotes/origin/HEAD", "refs/remotes/origin/main"] {
        git(root, &["update-ref", reference, "HEAD"]);
    }
    assert_eq!(Probe::start(root).finish().1, None);

    git(root, &["reset", "-q", "--hard", "HEAD~1"]);
    let (repo, stale) = Probe::start(root).finish();
    let stale = stale.expect("behind both refs");
    assert_eq!(repo, root);
    assert_eq!((stale.reference.as_str(), stale.behind), ("origin/main", 1));
}

/// Move the preferred ref after listing it. Its alias still names the newer
/// commit, so looking up the preferred name again would hide a real gap.
#[cfg(unix)]
#[test]
fn the_probe_counts_the_listed_commit_even_when_a_ref_moves() {
    use std::os::unix::fs::PermissionsExt;

    const CHILD: &str = "AETHYME_STALENESS_FIXTURE";
    if let Some(root) = std::env::var_os(CHILD) {
        let stale = Probe::start(Path::new(&root)).finish().1.unwrap();
        assert_eq!((stale.reference.as_str(), stale.behind), ("origin/main", 1));
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", "base"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", "next"]);
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(root, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
    git(root, &["reset", "-q", "--hard", "HEAD~1"]);

    // Scope the Git shim to a child process. Other tests may also be using Git.
    let shim = root.join("git");
    std::fs::write(
        &shim,
        r#"#!/bin/sh
set -eu
PATH=$ORIGINAL_GIT_PATH
git "$@"
if [ "$3" = for-each-ref ]; then
    git -C "$AETHYME_STALENESS_FIXTURE" update-ref refs/remotes/origin/main HEAD
fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    let name = std::thread::current().name().unwrap().to_owned();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name])
        .env(CHILD, root)
        .env("ORIGINAL_GIT_PATH", std::env::var_os("PATH").unwrap())
        .env("PATH", root)
        .status()
        .unwrap();
    assert!(status.success());
    git(
        root,
        &[
            "merge-base",
            "--is-ancestor",
            "refs/remotes/origin/main",
            "HEAD",
        ],
    );
}
