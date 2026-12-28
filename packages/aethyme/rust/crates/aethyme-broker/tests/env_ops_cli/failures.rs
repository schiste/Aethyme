//! A start, stop or removal that fails part way: what is rolled back, what is
//! kept for a retry, and that only recorded containers are ever named.

use super::fixture::{Fixture, STACK, make_executable};

const BIG: [&str; 4] = ["--profile", "big", "--reason", "needs the stack"];

/// The engine calls that remove a container or a project.
fn removals(fixture: &Fixture) -> Vec<String> {
    fixture
        .changes()
        .into_iter()
        .filter(|call| call.starts_with("rm ") || call.contains(" down "))
        .collect()
}

fn up_fails(fixture: &Fixture, code: &str) -> serde_json::Value {
    let mut args = vec!["env", "up"];
    args.extend(BIG);
    fixture.refused(&args, 1, code)
}

#[test]
fn a_compose_start_that_fails_part_way_stops_what_started_and_destroy_removes_it() {
    let fixture = Fixture::new(STACK);
    fixture.fail("compose-up", "no space left");
    let refused = up_fails(&fixture, "engine_error");
    let message = refused["message"].as_str().unwrap();
    assert!(message.contains("no space left"), "{message}");

    let env_id = fixture.only_environment();
    let boxed = fixture.recorded(&env_id, "box");
    let environment = fixture.environment(&env_id);
    assert_eq!(environment["phase"], "failed");
    assert_eq!(environment["last_error"]["component"], "stack");
    assert_eq!(
        environment["last_error"]["rollback_errors"],
        serde_json::json!([])
    );
    // The first component is stopped, not removed, and so is the half-made
    // project.
    assert!(
        fixture.changes().contains(&format!("stop {}", boxed[0])),
        "{:?}",
        fixture.changes()
    );
    assert_eq!(removals(&fixture), Vec::<String>::new());
    assert_eq!(fixture.containers().len(), 2);

    // A second `up` must not start beside what the first one left.
    fixture.heal("compose-up");
    fixture.forget_calls();
    let mut again = vec!["env", "up"];
    again.extend(BIG);
    let refused = fixture.refused(&again, 3, "wrong_phase");
    assert_eq!(
        refused["next_action"],
        format!(
            "run `aethyme env destroy {}` to settle the previous attempt before retrying up",
            "<id> --retry"
        )
    );
    assert_eq!(fixture.changes(), Vec::<String>::new());

    fixture.ok(&["env", "destroy", &env_id, "--retry"]);
    assert_eq!(fixture.containers(), Vec::<String>::new());
    assert_eq!(fixture.ran(), "destroy-stack\ndestroy-box\n");
    fixture.assert_foreign_untouched();
}

#[test]
fn a_rollback_whose_stop_fails_is_recorded() {
    let fixture = Fixture::new(STACK);
    fixture.fail("compose-up", "boom");
    fixture.fail("stop", "stop refused");
    up_fails(&fixture, "engine_error");
    let env_id = fixture.only_environment();
    let errors = fixture.environment(&env_id)["last_error"]["rollback_errors"].clone();
    assert_eq!(errors[0]["component"], "box", "{errors}");
    assert_eq!(errors[0]["code"], "engine_error", "{errors}");
    assert!(
        errors[0]["message"]
            .as_str()
            .unwrap()
            .contains("stop refused"),
        "{errors}"
    );
}

#[test]
fn a_container_run_that_prints_no_full_id_is_an_error() {
    let fixture = Fixture::new(STACK);
    std::fs::write(
        fixture.fake.join("run-output"),
        "warning: something\nabc123\n",
    )
    .unwrap();
    let refused = fixture.refused(&["env", "up"], 1, "engine_error");
    assert_eq!(
        refused["message"],
        "container engine: docker run printed \"abc123\", not a full container id"
    );
    // No identity was recorded, so nothing is stopped or removed.
    let changes = fixture.changes();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert!(changes[0].starts_with("run "), "{changes:?}");
    assert_eq!(
        fixture.environment(&fixture.only_environment())["phase"],
        "failed"
    );
}

#[test]
fn a_container_that_is_gone_after_start_is_reported_as_exited() {
    let fixture = Fixture::new(STACK);
    fixture.fail("inspect", "Error: No such object");
    let refused = fixture.refused(&["env", "up"], 1, "start_exited");
    assert!(
        refused["message"].as_str().unwrap().contains("box"),
        "{refused}"
    );
}

#[test]
fn an_engine_that_cannot_answer_an_inspect_does_not_count_as_gone() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&[]);
    let id = fixture.recorded(&env_id, "box");
    fixture.fail("inspect", "Cannot connect to the Docker daemon");
    fixture.forget_calls();
    fixture.ok(&["env", "down", &env_id]);
    assert_eq!(fixture.changes(), vec![format!("rm -f {}", id[0])]);
}

#[test]
fn a_container_already_gone_is_not_removed_again() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&[]);
    let id = fixture.recorded(&env_id, "box");
    std::fs::remove_file(fixture.fake.join("c").join(&id[0])).unwrap();
    fixture.forget_calls();
    fixture.ok(&["env", "down", &env_id]);
    assert_eq!(fixture.changes(), Vec::<String>::new());
    assert_eq!(fixture.ran(), "destroy-box\n");
}

#[test]
fn a_removal_that_fails_keeps_the_environment_for_a_retry() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&[]);
    let id = fixture.recorded(&env_id, "box");
    let secrets = fixture.directory(&env_id).join("box.env");
    fixture.fail("rm", "container is paused");

    let refused = fixture.refused(&["env", "down", &env_id], 1, "engine_error");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("container is paused"),
        "{refused}"
    );
    assert_eq!(fixture.phase(&env_id), "destroy_failed");
    assert_eq!(fixture.containers(), id);
    assert!(secrets.exists());
    assert_eq!(
        fixture.ran(),
        "",
        "the destroy hook waits for the container"
    );

    fixture.heal("rm");
    fixture.ok(&["env", "destroy", &env_id, "--retry"]);
    assert_eq!(fixture.containers(), Vec::<String>::new());
    assert!(!secrets.exists());
    assert_eq!(fixture.ran(), "destroy-box\n");
}

#[test]
fn a_failing_compose_down_removes_nothing_and_abandon_calls_no_engine() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&BIG);
    let containers = fixture.containers();
    fixture.fail("compose-down", "network in use");
    fixture.forget_calls();

    fixture.refused(&["env", "down", &env_id], 1, "engine_error");
    assert_eq!(fixture.containers(), containers);
    assert!(
        !fixture.changes().iter().any(|c| c.starts_with("rm ")),
        "{:?}",
        fixture.changes()
    );
    assert_eq!(fixture.phase(&env_id), "destroy_failed");
    assert_eq!(fixture.ran(), "");

    fixture.forget_calls();
    let abandoned = fixture.ok(&[
        "env",
        "destroy",
        &env_id,
        "--abandon",
        "--reason",
        "removed by hand",
    ]);
    assert_eq!(abandoned["abandoned"], true);
    assert_eq!(abandoned["phase"], "destroyed");
    assert_eq!(fixture.calls(), Vec::<String>::new());
    assert_eq!(fixture.containers(), containers);
}

/// A container the project's `down` does not remove, like a `compose run`
/// one-off.
fn one_off(fixture: &Fixture, project: &str) -> String {
    let id = "d".repeat(64);
    std::fs::write(
        fixture.fake.join("c").join(&id),
        format!("{project} oneoff"),
    )
    .unwrap();
    id
}

fn project(fixture: &Fixture, env_id: &str) -> String {
    let status = fixture.ok(&["env", "up", "--profile", "big", "--reason", "again"]);
    assert_eq!(status["env_id"], env_id);
    status["variables"]["AETHYME_ENV_COMPOSE_PROJECT"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn down_removes_the_projects_stragglers_and_nothing_else() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&BIG);
    let project = project(&fixture, &env_id);
    let straggler = one_off(&fixture, &project);
    let other = "c".repeat(64);
    std::fs::write(
        fixture.fake.join("c").join(&other),
        format!("{project}-other"),
    )
    .unwrap();
    let boxed = fixture.recorded(&env_id, "box");
    let labels = fixture.directory(&env_id).join("stack.compose-labels.yml");
    let written = std::fs::read_to_string(&labels).unwrap();
    assert!(
        written.starts_with("services:\n  \"db\":\n    labels:\n"),
        "{written}"
    );
    assert!(
        written.contains(&format!("\"aethyme.env\": \"{env_id}\"")),
        "{written}"
    );
    fixture.forget_calls();

    fixture.ok(&["env", "down", &env_id]);
    assert_eq!(
        fixture.changes(),
        vec![
            format!("compose -p {project} down -v --remove-orphans"),
            format!("rm -f {straggler}"),
            format!("compose -p {project} down -v --remove-orphans"),
            format!("rm -f {}", boxed[0]),
        ]
    );
    assert_eq!(fixture.containers(), vec![other]);
    assert!(!labels.exists());
    fixture.assert_foreign_untouched();
}

#[test]
fn a_project_that_still_has_containers_is_not_reported_down() {
    for (switch, expected, attempts) in [
        // The engine reports the removal done and keeps the container.
        ("sticky", "still has 1 container(s) after down", 1),
        ("fail-rm", "cannot remove", 3),
    ] {
        let fixture = Fixture::new(STACK);
        let env_id = fixture.up(&BIG);
        let straggler = one_off(&fixture, &project(&fixture, &env_id));
        std::fs::write(fixture.fake.join(switch), "cannot remove").unwrap();
        fixture.forget_calls();

        let refused = fixture.refused(&["env", "down", &env_id], 1, "engine_error");
        let message = refused["message"].as_str().unwrap();
        assert!(message.contains(expected), "{message}");
        let tries = fixture
            .changes()
            .iter()
            .filter(|c| **c == format!("rm -f {straggler}"))
            .count();
        assert_eq!(tries, attempts, "{:?}", fixture.changes());
        assert_eq!(fixture.phase(&env_id), "destroy_failed");
        assert_eq!(fixture.ran(), "", "no destroy hook ran");
    }
}

#[test]
fn a_container_list_with_a_short_id_removes_nothing() {
    let fixture = Fixture::new(STACK);
    let env_id = fixture.up(&BIG);
    std::fs::write(fixture.fake.join("ps-output"), "abc123\n").unwrap();
    fixture.forget_calls();
    let refused = fixture.refused(&["env", "down", &env_id], 1, "engine_error");
    assert_eq!(
        refused["message"],
        "container engine: docker printed a non-full container id \"abc123\""
    );
    assert!(
        !fixture.changes().iter().any(|c| c.starts_with("rm ")),
        "{:?}",
        fixture.changes()
    );
    assert_eq!(fixture.phase(&env_id), "destroy_failed");
}

#[test]
fn a_standalone_compose_is_used_when_the_plugin_does_not_answer() {
    let fixture = Fixture::new(STACK);
    fixture.fail("compose-version", "not a docker command");
    let standalone = fixture.fake.join("docker-compose");
    std::fs::write(
        &standalone,
        "#!/bin/sh\nd=$(dirname \"$0\")\necho \"$*\" >>\"$d/standalone\"\n\
         STANDALONE=1 exec \"$d/docker\" compose \"$@\"\n",
    )
    .unwrap();
    make_executable(&standalone);

    let env_id = fixture.up(&BIG);
    fixture.ok(&["env", "down", &env_id]);
    let used = std::fs::read_to_string(fixture.fake.join("standalone")).unwrap();
    assert!(used.contains("up -d db"), "{used}");
    assert!(used.contains("down -v --remove-orphans"), "{used}");
    assert_eq!(fixture.containers(), Vec::<String>::new());
}
