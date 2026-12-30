//! A single container across stop, start and removal: the same one comes back,
//! and one that nobody recorded is still removed, but only if it is ours.

use super::fixture::{Fixture, STACK};
use super::refusals::record_identity;

#[test]
fn park_wake_and_restart_keep_the_same_container() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&[]);
    let id = fixture.recorded(&env_id, "box");
    let stop = format!("stop {}", id[0]);
    let start = format!("start {}", id[0]);

    fixture.forget_calls();
    fixture.ok(&["env", "park", &env_id]);
    fixture.ok(&["env", "wake", &env_id]);
    assert_eq!(fixture.changes(), vec![stop.clone(), start.clone()]);
    assert_eq!(fixture.phase(&env_id), "active");

    fixture.forget_calls();
    fixture.ok(&["env", "restart", &env_id]);
    assert_eq!(fixture.changes(), vec![stop, start]);
    assert_eq!(fixture.recorded(&env_id, "box"), id);
    assert_eq!(fixture.containers(), id);

    fixture.ok(&["env", "down", &env_id]);
    assert_eq!(fixture.containers(), Vec::<String>::new());
}

#[test]
fn a_container_left_by_a_failed_run_is_removed_by_destroy() {
    let fixture = Fixture::new(STACK);
    fixture.fail("half-run", "port is already allocated");
    fixture.refused(&["env", "up"], 1, "engine_error");
    let env_id = fixture.only_environment();
    let left = fixture.containers();
    assert_eq!(left.len(), 1);

    fixture.forget_calls();
    fixture.ok(&["env", "destroy", &env_id, "--retry"]);
    assert_eq!(fixture.changes(), vec![format!("rm -f {}", left[0])]);
    assert_eq!(fixture.containers(), Vec::<String>::new());
    fixture.assert_foreign_untouched();
}

#[test]
fn a_record_that_names_no_container_does_not_hide_the_one_that_runs() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&[]);
    record_identity(&fixture, &env_id, "box", r#"{"kind":"none"}"#);
    fixture.ok(&["env", "down", &env_id]);
    assert_eq!(fixture.containers(), Vec::<String>::new());
    assert_eq!(fixture.phase(&env_id), "destroyed");
}

#[test]
fn a_container_with_our_name_and_other_labels_is_left_alone() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&[]);
    let id = fixture.recorded(&env_id, "box").remove(0);
    record_identity(&fixture, &env_id, "box", r#"{"kind":"none"}"#);
    let labels = fixture.fake.join("l").join(&id);
    let ours = std::fs::read_to_string(&labels).unwrap();
    // One label short of ours is not ours.
    let other = ours.replace(&env_id, "env-of-someone-else");
    assert_ne!(ours, other);
    std::fs::write(&labels, other).unwrap();
    fixture.forget_calls();

    let refused = fixture.refused(&["env", "down", &env_id], 1, "identity_unproven");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("its labels do not name this environment"),
        "{refused}"
    );
    assert_eq!(fixture.changes(), Vec::<String>::new());
    assert_eq!(fixture.phase(&env_id), "destroy_failed");
}

#[test]
fn a_container_the_engine_keeps_is_not_reported_removed() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&[]);
    std::fs::write(fixture.fake.join("sticky"), "").unwrap();
    let refused = fixture.refused(&["env", "down", &env_id], 1, "engine_error");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("still exists after its removal"),
        "{refused}"
    );
    assert_eq!(fixture.phase(&env_id), "destroy_failed");
}
