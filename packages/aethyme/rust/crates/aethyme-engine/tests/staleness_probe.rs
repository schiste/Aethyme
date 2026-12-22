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
