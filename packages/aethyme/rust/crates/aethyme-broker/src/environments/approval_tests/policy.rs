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
fn a_default_branch_that_does_not_resolve_refuses_and_names_the_fix() {
    let fixture = Fixture::new(STACK);
    fixture.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let refused = fixture.up().unwrap_err();
    assert_eq!(refused.code(), "environment_approval_policy_unreadable");
    assert!(refused.to_string().contains("set-head"), "{refused}");
    assert_eq!(fixture.ran(), "");
}
