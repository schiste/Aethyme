//! `up`, `wake`, `restart` and what never asks.

use std::time::Duration;

use super::super::store::EnvironmentPhase;
use super::fixture::{Fixture, REQUIRED, STACK};

#[test]
fn without_the_setting_nothing_reads_the_trust_record() {
    let fixture = Fixture::new(STACK);
    // A record that cannot be parsed: any lookup would refuse.
    let record =
        crate::broker::gate_trust::record_path_for_host_state(&fixture.repo, fixture.temp.path())
            .unwrap();
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(&record, "not json").unwrap();
    let env_id = fixture.up().unwrap().env_id;
    fixture.lifecycle().down(&env_id, None).unwrap();
    assert!(fixture.ran().contains("start"), "{}", fixture.ran());

    fixture.commit(".aethyme/config.toml", REQUIRED);
    let refused = fixture.up().unwrap_err();
    assert_eq!(refused.code(), "environment_approval_policy_unreadable");
}

#[test]
fn unapproved_commands_run_nothing_and_cleanup_still_works() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up().unwrap().env_id;
    fixture.commit(".aethyme/config.toml", REQUIRED);
    let before = fixture.ran();

    // Already up with this snapshot: nothing new runs, so nothing is asked.
    fixture.up().unwrap();
    let refused = fixture.lifecycle().restart(&env_id, None).unwrap_err();
    assert_eq!(refused.code(), "environment_commands_not_approved");
    assert_eq!(fixture.ran(), before, "a refused restart stops nothing");

    fixture.lifecycle().park(&env_id, "test").unwrap();
    let parked = fixture.ran();
    let refused = fixture
        .lifecycle()
        .wake(&env_id, Duration::from_secs(2))
        .unwrap_err();
    let message = refused.to_string();
    assert!(message.contains("require_approval"), "{message}");
    assert!(message.contains("api (never approved)"), "{message}");
    assert!(message.contains("advanced trust --repo"), "{message}");
    assert_eq!(fixture.ran(), parked);
    let record = fixture.lifecycle().store.resolve(&env_id).unwrap();
    assert_eq!(record.phase, EnvironmentPhase::Parked);

    fixture.lifecycle().down(&env_id, None).unwrap();
    assert!(fixture.ran().contains("destroy"), "{}", fixture.ran());
    let after = fixture.ran();
    let refused = fixture.up().unwrap_err();
    assert_eq!(refused.code(), "environment_commands_not_approved");
    assert_eq!(fixture.ran(), after);
}

#[test]
fn a_changed_command_needs_approval_and_an_unrelated_edit_does_not() {
    let fixture = Fixture::new(STACK);
    fixture.commit(".aethyme/config.toml", REQUIRED);
    fixture.approve();
    let env_id = fixture.up().unwrap().env_id;
    fixture.lifecycle().down(&env_id, None).unwrap();

    let unrelated = STACK.replace("schema = 1", "schema = 1\ndefault_idle_seconds = 77");
    fixture.commit(".aethyme/environments.toml", &unrelated);
    fixture.up().unwrap();
    fixture.lifecycle().down(&env_id, None).unwrap();

    for (from, to, field) in [
        ("echo start", "echo started", "start changed"),
        ("env = { ", "env = { MODE = \"x\", ", "env changed"),
    ] {
        fixture.commit(".aethyme/environments.toml", &STACK.replace(from, to));
        let before = fixture.ran();
        let message = fixture.up().unwrap_err().to_string();
        assert!(message.contains(field), "{message}");
        assert_eq!(fixture.ran(), before);
    }
}
