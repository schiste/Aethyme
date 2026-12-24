use std::process::Command;

use super::*;

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

fn repository() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for command in [
        &["init", "-q"][..],
        &["remote", "add", "origin", "https://example.invalid/o/r.git"],
        &["remote", "add", "helper", "ext::sh -c true"],
        &["remote", "add", "custom", "https://example.invalid/o/r.git"],
        &["config", "remote.custom.uploadpack", "my-upload-pack"],
    ] {
        let status = Command::new("git")
            .args(command)
            .current_dir(root.path())
            .status()
            .unwrap();
        assert!(status.success(), "git {command:?}");
    }
    root
}

#[test]
fn only_an_exited_fetch_that_ran_nothing_but_git_is_settled() {
    let root = repository();
    let settle = |parts: &[&str], code: Option<i32>| {
        settle_exited_fetch(&args(parts), code, root.path(), Some("origin"))
    };
    for spelling in [
        &["fetch"][..],
        &["fetch", "origin"],
        &["fetch", "--prune", "--write-commit-graph", "origin", "main"],
        &["fetch", "--depth=1", "--", "origin"],
    ] {
        for code in [1, 128] {
            let settled = settle(spelling, Some(code)).expect("understood fetch");
            assert_eq!(settled["failure_class"], EXITED_FETCH_FAILED);
        }
    }
    // Ended by a signal, or not a failure at all.
    assert!(settle(&["fetch", "origin"], None).is_none());
    assert!(settle(&["fetch", "origin"], Some(0)).is_none());
    for spelling in [
        &["push", "origin", "main"][..],
        &["pull", "origin"],
        &["fetch", "--upload-pack=x", "origin"],
        &["fetch", "--upload-pack", "x", "origin"],
        &["fetch", "--recurse-submodules", "origin"],
        &["fetch", "--all"],
        &["fetch", "ext::sh -c true"],
        &["fetch", "helper"],
        &["fetch", "custom"],
        &["fetch", "unknown-remote"],
        &["-c", "core.sshCommand=x", "fetch", "origin"],
    ] {
        assert!(settle(spelling, Some(128)).is_none(), "{spelling:?}");
    }
}
