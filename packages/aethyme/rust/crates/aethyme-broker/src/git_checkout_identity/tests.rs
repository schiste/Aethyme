use super::{config_keeps_the_layout, from_files, prove};
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// A main checkout and one linked worktree, below a path without symlinks.
fn checkouts(fixture: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    let base = fixture.path().canonicalize().unwrap();
    let main = base.join("main");
    let linked = base.join("linked");
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "base"]);
    git(
        &main,
        &["worktree", "add", "-q", linked.to_str().unwrap(), "-b", "l"],
    );
    (main, linked)
}

#[test]
fn every_answer_is_the_one_git_gives() {
    let fixture = tempfile::tempdir().unwrap();
    let (main, linked) = checkouts(&fixture);
    let through_link = fixture.path().join("alias");
    std::os::unix::fs::symlink(&main, &through_link).unwrap();
    for path in [&main, &linked, &through_link] {
        let found = prove(path).unwrap_or_else(|reason| panic!("{path:?}: {reason}"));
        assert_eq!(
            found.root,
            PathBuf::from(git(path, &["rev-parse", "--show-toplevel"]))
        );
        let common = git(path, &["rev-parse", "--git-common-dir"]);
        assert_eq!(
            found.common_dir,
            path.join(common).canonicalize().unwrap(),
            "{path:?}"
        );
    }
    git(&main, &["checkout", "-q", "--detach"]);
    assert!(prove(&main).is_ok(), "a detached HEAD is ordinary");
    assert_eq!(from_files(&main), None, "only a command that asks for it");
}

#[test]
fn an_unusual_checkout_is_left_to_git() {
    let fixture = tempfile::tempdir().unwrap();
    let (main, linked) = checkouts(&fixture);
    let nested = main.join("nested");
    std::fs::create_dir(&nested).unwrap();
    assert_eq!(prove(&nested), Err("not_root"));
    assert_eq!(prove(&main.join("missing")), Err("path"));

    // Git takes the top level from these, so files alone would be wrong.
    let elsewhere = fixture.path().canonicalize().unwrap().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    git(
        &main,
        &["config", "core.worktree", elsewhere.to_str().unwrap()],
    );
    assert_ne!(
        PathBuf::from(git(&main, &["rev-parse", "--show-toplevel"])),
        main
    );
    assert_eq!(prove(&main), Err("config"));
    git(&main, &["config", "--unset", "core.worktree"]);
    assert!(prove(&main).is_ok());

    std::fs::write(main.join(".git/worktrees/linked/config.worktree"), "").unwrap();
    assert_eq!(prove(&linked), Err("config"));
    std::fs::remove_file(main.join(".git/worktrees/linked/config.worktree")).unwrap();
    assert!(prove(&linked).is_ok());

    std::fs::write(main.join(".git/HEAD"), "garbage\n").unwrap();
    assert_eq!(prove(&main), Err("git_dir"));
    std::fs::write(linked.join(".git"), "gitdir: /nowhere\n").unwrap();
    assert_eq!(prove(&linked), Err("registration"));
}

#[test]
fn only_a_plain_configuration_keeps_the_layout() {
    let plain = "[core]\n\trepositoryformatversion = 1\n\tbare = false\n[extensions]\n\t\
                 relativeWorktrees = true\n[branch \"worktree\"]\n\tremote = origin\n";
    assert!(config_keeps_the_layout(plain));
    for unusual in [
        "[core]\nbare = true",
        "[core]\nbare",
        "[CORE]\nWorkTree = /x",
        "[core] worktree = /x",
        "[core]\nrepositoryformatversion = 2",
        "[extensions]\nrefStorage = reftable",
        "[core]\neditor = a\\\nworktree = /x",
    ] {
        assert!(!config_keeps_the_layout(unusual), "{unusual}");
    }
}
