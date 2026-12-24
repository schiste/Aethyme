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
