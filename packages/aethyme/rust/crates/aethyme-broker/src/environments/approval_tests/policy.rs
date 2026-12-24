//! Where the requirement comes from.

use super::fixture::{Fixture, REQUIRED, STACK};

#[test]
fn a_session_branch_cannot_switch_it_off() {
    let fixture = Fixture::new(STACK);
    fixture.commit(".aethyme/config.toml", REQUIRED);
    fixture.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    fixture.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    fixture.git(&["switch", "-qc", "agent/off"]);
    fixture.commit(
        ".aethyme/config.toml",
        "[environments]\nrequire_approval = false\n",
    );
    let refused = fixture.up().unwrap_err();
    assert_eq!(refused.code(), "environment_commands_not_approved");
    assert!(refused.to_string().contains("default branch"), "{refused}");
    assert_eq!(fixture.ran(), "");
}

#[test]
fn a_policy_that_cannot_be_read_is_not_taken_for_off() {
    let fixture = Fixture::new(STACK);
    for text in [
        "[environments]\nrequire_approval = \"yes\"\n",
        "[environments]\nrequire_aproval = true\n",
        "[environments\n",
    ] {
        fixture.commit(".aethyme/config.toml", text);
        let refused = fixture.up().unwrap_err();
        assert_eq!(
            refused.code(),
            "environment_approval_policy_unreadable",
            "{text}: {refused}"
        );
    }
    assert_eq!(fixture.ran(), "");
}

#[test]
fn a_bare_clone_or_a_separate_git_directory_still_asks() {
    for bare in [true, false] {
        let mut fixture = Fixture::new(STACK);
        fixture.commit(".aethyme/config.toml", REQUIRED);
        let other = tempfile::tempdir().unwrap();
        let git_dir = other.path().join("repo.git");
        let git_dir = git_dir.to_str().unwrap();
        if bare {
            fixture.git(&["clone", "-q", "--bare", ".", git_dir]);
            let linked = other.path().join("linked");
            let linked_arg = linked.to_str().unwrap();
            fixture.git(&["--git-dir", git_dir, "worktree", "add", "-q", linked_arg]);
            fixture.repo = linked.canonicalize().unwrap();
        } else {
            fixture.git(&["init", "-q", "--separate-git-dir", git_dir]);
        }
        let refused = fixture.up().unwrap_err();
        assert_eq!(
            refused.code(),
            "environment_commands_not_approved",
            "bare={bare}: {refused}"
        );
        assert_eq!(fixture.ran(), "");
    }
}

#[test]
fn a_declared_variable_named_like_an_injected_one_needs_approval() {
    let file = STACK.replace("env = { ", "env = { AETHYME_SHARED_X = \"1\", ");
    let fixture = Fixture::new(&file);
    fixture.commit(".aethyme/config.toml", REQUIRED);
    fixture.approve();
    fixture.commit(
        ".aethyme/environments.toml",
        &file.replace("AETHYME_SHARED_X = \"1\"", "AETHYME_SHARED_X = \"2\""),
    );
    let refused = fixture.up().unwrap_err();
    assert_eq!(refused.code(), "environment_commands_not_approved");
    assert_eq!(fixture.ran(), "");
}

#[test]
fn a_dangling_default_branch_without_the_setting_starts() {
    let fixture = Fixture::new(STACK);
    fixture.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let env_id = fixture.up().unwrap().env_id;
    fixture.lifecycle().down(&env_id, None).unwrap();
}

#[test]
fn a_dangling_default_branch_still_reads_the_main_checkouts_file() {
    let mut fixture = Fixture::new(STACK);
    fixture.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let other = tempfile::tempdir().unwrap();
    let linked = other.path().join("linked");
    fixture.git(&[
        "worktree",
        "add",
        "-qb",
        "agent/x",
        linked.to_str().unwrap(),
    ]);
    // Only the main checkout's file says it, uncommitted.
    std::fs::create_dir_all(fixture.repo.join(".aethyme")).unwrap();
    std::fs::write(fixture.repo.join(".aethyme/config.toml"), REQUIRED).unwrap();
    fixture.repo = linked.canonicalize().unwrap();
    let refused = fixture.up().unwrap_err();
    assert_eq!(
        refused.code(),
        "environment_commands_not_approved",
        "{refused}"
    );
    assert_eq!(fixture.ran(), "");
}

#[test]
fn a_session_worktree_uses_the_main_checkouts_default_branch() {
    let mut fixture = Fixture::new(STACK);
    fixture.commit(".aethyme/config.toml", REQUIRED);
    fixture.git(&["remote", "add", "origin", "."]);
    fixture.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    fixture.git(&["branch", "-q", "--set-upstream-to=origin/main"]);
    // No origin/HEAD, and neither checkout's file says true any more.
    fixture.commit(".aethyme/config.toml", "");
    let other = tempfile::tempdir().unwrap();
    let linked = other.path().join("linked");
    fixture.git(&[
        "worktree",
        "add",
        "-qb",
        "agent/x",
        linked.to_str().unwrap(),
    ]);
    fixture.repo = linked.canonicalize().unwrap();
    let refused = fixture.up().unwrap_err();
    assert_eq!(
        refused.code(),
        "environment_commands_not_approved",
        "{refused}"
    );
    assert_eq!(fixture.ran(), "");
}

#[test]
fn two_bare_clones_in_one_directory_do_not_share_an_approval() {
    let mut fixture = Fixture::new(STACK);
    fixture.commit(".aethyme/config.toml", REQUIRED);
    let origin = fixture.repo.clone();
    let other = tempfile::tempdir().unwrap();
    let linked: Vec<_> = ["one", "two"]
        .iter()
        .map(|name| {
            let bare = other.path().join(format!("{name}.git"));
            let bare = bare.to_str().unwrap();
            let linked = other.path().join(name);
            fixture.repo = origin.clone();
            fixture.git(&["clone", "-q", "--bare", ".", bare]);
            let path = linked.to_str().unwrap();
            fixture.git(&["--git-dir", bare, "worktree", "add", "-q", path]);
            linked.canonicalize().unwrap()
        })
        .collect();
    fixture.repo = linked[0].clone();
    fixture.approve();
    fixture.repo = linked[1].clone();
    let refused = fixture.up().unwrap_err();
    assert_eq!(refused.code(), "environment_commands_not_approved");
    assert_eq!(fixture.ran(), "");
}
