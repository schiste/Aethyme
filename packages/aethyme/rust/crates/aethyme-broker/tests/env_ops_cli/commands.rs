//! What the verbs do when nothing stands in their way.

use std::process::{Command, Stdio};
use std::time::Duration;

use super::fixture::{CLI, COMPOSE, Fixture, STACK};

#[test]
fn a_container_environment_comes_up_with_its_secrets_kept_out_of_argv_and_goes_down() {
    // A real supervisor: it holds the leases and leaves once nothing is live.
    let fixture = Fixture::bare(STACK);
    let up = fixture.ok(&["env", "up"]);
    assert_eq!(up["schema"], "aethyme.env-up/v1");
    assert!(up.get("warning").is_none(), "{up}");
    let env_id = up["env_id"].as_str().unwrap().to_string();
    let run = fixture.changes().remove(0);
    assert!(run.starts_with("run -d --name "), "{run}");
    assert!(
        run.contains(&format!("--label aethyme.env={env_id} ")),
        "{run}"
    );
    assert!(run.contains("--label aethyme.component=box "), "{run}");
    assert!(run.ends_with(" alpine:3.20"), "{run}");
    assert!(!run.contains("s3cret"), "{run}");
    let passed = std::fs::read_to_string(fixture.fake.join("env-file")).unwrap();
    assert!(passed.contains("FIXTURE_SECRET=s3cret\n"), "{passed}");
    assert!(
        passed.contains(&format!("AETHYME_ENV_ID={env_id}\n")),
        "{passed}"
    );
    let mode = std::fs::read_to_string(fixture.fake.join("env-mode")).unwrap();
    assert_eq!(mode.trim(), "-rw-------");

    // Up again changes nothing.
    fixture.forget_calls();
    assert_eq!(fixture.up(&[]), env_id);
    assert_eq!(fixture.changes(), Vec::<String>::new());

    let id = fixture.recorded(&env_id, "box");
    fixture.forget_calls();
    let text = fixture.run(&["env", "down", &env_id]);
    assert!(text.status.success(), "{text:?}");
    assert_eq!(
        String::from_utf8_lossy(&text.stdout),
        format!("environment {env_id} (box) is destroyed\n")
    );
    assert_eq!(fixture.changes(), vec![format!("rm -f {}", id[0])]);
    assert!(!fixture.directory(&env_id).join("box.env").exists());
    fixture.assert_foreign_untouched();
}

#[test]
fn each_worktree_gets_and_loses_only_its_own_environment() {
    let fixture = Fixture::new(STACK);
    let second = fixture.worktree("second");
    let big = ["--profile", "big", "--reason", "needs the stack"];
    let mine = fixture.up(&big);
    let my_containers = fixture.containers();
    let theirs = fixture.up_in(&second, &big);
    assert_ne!(mine, theirs);
    fixture.forget_calls();

    fixture.ok_in(&second, &["env", "down", &theirs]);
    assert_eq!(fixture.containers(), my_containers);
    for id in &my_containers {
        assert!(
            !fixture.changes().iter().any(|call| call.contains(id)),
            "{:?}",
            fixture.changes()
        );
    }
    assert_eq!(fixture.phase(&mine), "active");
    fixture.assert_foreign_untouched();
}

#[test]
fn an_orphaned_environment_is_swept_and_its_neighbour_is_left() {
    let fixture = Fixture::new(STACK);
    let second = fixture.worktree("second");
    let mine = fixture.up(&[]);
    let kept = fixture.containers();
    let theirs = fixture.up_in(&second, &[]);
    std::fs::remove_dir_all(&second).unwrap();

    let swept = fixture.ok(&["env", "sweep"]);
    assert!(swept.to_string().contains(&theirs), "{swept}");
    assert_eq!(fixture.containers(), kept);
    assert_eq!(fixture.phase(&mine), "active");
    assert_eq!(fixture.phase(&theirs), "destroyed");
}

/// Run a foreground supervisor. One that never finds its work done is stopped
/// and reported, instead of hanging the test. It sends its own output to the
/// supervisor log, so only its exit tells when it has left.
fn supervise_until_it_leaves(fixture: &Fixture, orphan: &str) {
    let mut command = fixture.command_in(&fixture.repo, &["env", "supervise"]);
    let mut child = command.stdout(Stdio::null()).spawn().unwrap();
    let pid = child.id().to_string();
    let (done, left) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || done.send(child.wait().unwrap()).unwrap());
    let outcome = left.recv_timeout(Duration::from_secs(120));
    if outcome.is_err() {
        assert!(
            Command::new("kill")
                .args(["-9", &pid])
                .status()
                .unwrap()
                .success()
        );
    }
    waiter.join().unwrap();
    let status = outcome.unwrap_or_else(|_| {
        panic!(
            "the supervisor did not leave; the orphan is {}",
            fixture.phase(orphan)
        )
    });
    assert!(status.success(), "{status:?}");
}

#[test]
fn the_supervisor_sweeps_an_orphan_and_leaves_once_nothing_is_live() {
    let fixture = Fixture::new(STACK);
    let second = fixture.worktree("second");
    let theirs = fixture.up_in(&second, &[]);
    std::fs::remove_dir_all(&second).unwrap();
    // The blocked log no longer matters to a foreground supervisor.
    std::fs::remove_dir(fixture.state.join("environments/supervisor.log")).unwrap();
    fixture.forget_calls();

    supervise_until_it_leaves(&fixture, &theirs);
    assert_eq!(fixture.phase(&theirs), "destroyed");
    assert_eq!(fixture.containers(), Vec::<String>::new());
    assert_eq!(fixture.ran(), "destroy-box\n");
    fixture.assert_foreign_untouched();
}

#[test]
fn park_wake_restart_and_touch_act_on_the_projects_containers() {
    let fixture = Fixture::new(COMPOSE);
    let up = fixture.ok(&["env", "up"]);
    let env_id = up["env_id"].as_str().unwrap().to_string();
    let project = up["variables"]["AETHYME_ENV_COMPOSE_PROJECT"]
        .as_str()
        .unwrap()
        .to_string();
    let warning = up["warning"].as_str().unwrap();
    assert!(warning.starts_with("no supervisor ("), "{warning}");
    let stop = format!("compose -p {project} stop");

    fixture.forget_calls();
    let parked = fixture.ok(&["env", "park", &env_id]);
    assert_eq!(parked["schema"], "aethyme.env-park/v1");
    assert_eq!(parked["phase"], "parked");
    assert_eq!(fixture.changes(), vec![stop.clone()]);

    let woken = fixture.run(&["env", "wake", &env_id]);
    assert!(woken.status.success(), "{woken:?}");
    let text = String::from_utf8_lossy(&woken.stdout);
    assert!(
        text.starts_with(&format!("environment {env_id} (stack) is active\n")),
        "{text}"
    );
    assert!(text.contains("warning: no supervisor ("), "{text}");

    fixture.forget_calls();
    let restarted = fixture.ok(&["env", "restart", &env_id]);
    assert_eq!(restarted["schema"], "aethyme.env-restart/v1");
    assert_eq!(restarted["restarted"], serde_json::json!(["stack"]));
    let changes = fixture.changes();
    assert_eq!(changes[0], stop, "{changes:?}");
    assert!(changes[1].ends_with(" up -d db"), "{changes:?}");
    assert_eq!(changes.len(), 2, "{changes:?}");

    fixture.forget_calls();
    let touched = fixture.ok(&["env", "touch", &env_id[..12]]);
    assert_eq!(touched["schema"], "aethyme.env-touch/v1");
    assert_eq!(touched["env_id"], env_id.as_str());
    assert_eq!(fixture.calls(), Vec::<String>::new());
}

#[test]
fn a_failed_stop_keeps_the_environment_quarantined() {
    let fixture = Fixture::new(COMPOSE);
    let env_id = fixture.up(&[]);
    fixture.fail("compose-stop", "daemon is busy");
    let refused = fixture.refused(&["env", "park", &env_id], 1, "engine_error");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("daemon is busy"),
        "{refused}"
    );
    assert_eq!(fixture.phase(&env_id), "quarantined");
    assert_eq!(fixture.containers().len(), 1);
}

#[test]
fn exec_passes_the_environment_and_the_exit_status_and_wakes_a_parked_one() {
    let fixture = Fixture::new(COMPOSE);
    let env_id = fixture.up(&[]);
    let seen = fixture.run(&[
        "env",
        "exec",
        &env_id,
        "--",
        "sh",
        "-c",
        "printf '%s %s' \"$AETHYME_ENV_ID\" \"$AETHYME_ENV_COMPOSE_PROJECT\"; exit 7",
    ]);
    assert_eq!(seen.status.code(), Some(7), "{seen:?}");
    let stdout = String::from_utf8_lossy(&seen.stdout).into_owned();
    assert!(stdout.starts_with(&format!("{env_id} ")), "{stdout}");
    assert!(stdout.len() > env_id.len() + 1, "{stdout}");

    let killed = fixture.run(&["env", "exec", &env_id, "--", "sh", "-c", "kill -9 $$"]);
    assert_eq!(killed.status.code(), Some(1), "{killed:?}");

    fixture.ok(&["env", "park", &env_id]);
    fixture.forget_calls();
    let woken = fixture.run(&["env", "exec", &env_id, "--", "true"]);
    assert!(woken.status.success(), "{woken:?}");
    assert!(
        fixture.changes().iter().any(|c| c.ends_with(" up -d db")),
        "{:?}",
        fixture.changes()
    );
    assert_eq!(fixture.phase(&env_id), "active");
}

#[test]
fn an_optional_component_stays_once_selected() {
    let fixture = Fixture::new(COMPOSE);
    let env_id = fixture.up(&[]);
    assert_eq!(fixture.ran(), "");
    assert_eq!(fixture.up(&["--component", "extra"]), env_id);
    assert_eq!(fixture.ran(), "provision-extra\n");
    assert_eq!(fixture.up(&[]), env_id);
    assert_eq!(fixture.ran(), "provision-extra\n");
    fixture.ok(&["env", "down", &env_id]);
    assert_eq!(
        fixture.ran(),
        "provision-extra\ndestroy-extra\ndestroy-stack\n"
    );
}

#[test]
fn a_profile_without_components_starts_nothing() {
    let fixture =
        Fixture::new(&STACK.replace("default_profile = \"box\"", "default_profile = \"none\""));
    let up = fixture.ok(&["env", "up"]);
    assert_eq!(up["nothing_needed"], true, "{up}");
    assert_eq!(up["profile"], "none");
    assert_eq!(up["inference"]["minimum"], "none");
    let text = fixture.run(&["env", "up"]);
    assert_eq!(
        String::from_utf8_lossy(&text.stdout),
        "no environment needed (profile none has no components)\n"
    );
    assert_eq!(fixture.calls(), Vec::<String>::new());
    fixture.no_environment();

    // A higher environment of this worktree is reused rather than ignored,
    // and why it is higher is kept in its history.
    let env_id = fixture.up(&["--profile", "box", "--reason", "debugging"]);
    fixture.forget_calls();
    assert_eq!(fixture.up(&[]), env_id);
    assert_eq!(fixture.changes(), Vec::<String>::new());
    let history = fixture.ok(&["env", "history", &env_id]);
    let note = history["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["reason"] == "profile above inferred minimum")
        .unwrap_or_else(|| panic!("{history}"));
    assert_eq!(note["detail"]["reason"], "debugging");
    assert_eq!(note["detail"]["inferred_minimum"], "none");
}

#[test]
fn the_missing_diff_base_is_said_only_when_there_is_none() {
    let fixture = Fixture::new(COMPOSE);
    let without = fixture.ok(&["env", "up"]);
    assert!(
        without["inference_warning"]
            .as_str()
            .unwrap()
            .starts_with("no diff base"),
        "{without}"
    );
    fixture.git(&["branch", "aethyme/integration"]);
    let with = fixture.ok(&["env", "up"]);
    assert!(with.get("inference_warning").is_none(), "{with}");
    assert_eq!(
        with["inference"]["base"],
        fixture.git(&["rev-parse", "HEAD"])
    );
}

#[test]
fn a_higher_minimum_replaces_the_cheaper_environment() {
    let fixture = Fixture::new(STACK);
    let cheap = fixture.up(&[]);
    let old = fixture.recorded(&cheap, "box");
    fixture.write("db/schema.sql", "one\n");

    let up = fixture.ok(&["env", "up"]);
    assert_eq!(up["profile"], "big");
    assert_eq!(up["replaced"], serde_json::json!([cheap]));
    assert!(up.get("kept_below_minimum").is_none(), "{up}");
    assert_eq!(fixture.phase(&cheap), "destroyed");
    assert!(!fixture.containers().contains(&old[0]));
    assert_eq!(fixture.containers().len(), 2);
    fixture.assert_foreign_untouched();
}

#[test]
fn a_pinned_or_busy_cheaper_environment_is_kept() {
    let fixture = Fixture::new(STACK);
    let cheap = fixture.up(&[]);
    let old = fixture.recorded(&cheap, "box");
    fixture.write("db/schema.sql", "one\n");

    // `env up` run under `env exec` finds the environment busy.
    let busy = fixture.run(&["env", "exec", &cheap, "--", CLI, "env", "up"]);
    assert!(busy.status.success(), "{busy:?}");
    let text = String::from_utf8_lossy(&busy.stdout);
    assert!(
        text.contains(&format!(
            "kept below-minimum environment {cheap}: busy (`env exec` running); `env down {cheap}` when done\n"
        )),
        "{text}"
    );

    fixture.ok(&["env", "pin", &cheap, "--for", "3600", "--reason", "demo"]);
    let up = fixture.ok(&["env", "up"]);
    assert_eq!(
        up["kept_below_minimum"],
        serde_json::json!([[cheap, "pinned"]])
    );
    assert_eq!(fixture.phase(&cheap), "active");
    assert!(fixture.containers().contains(&old[0]));
    assert!(!fixture.calls().contains(&format!("rm -f {}", old[0])));
}

#[test]
fn a_cheaper_environment_that_cannot_be_removed_is_reported_and_kept() {
    let fixture = Fixture::new(STACK);
    let cheap = fixture.up(&[]);
    fixture.write("db/schema.sql", "one\n");
    fixture.fail("rm", "container is paused");

    let first = fixture.ok(&["env", "up"]);
    let why = first["kept_below_minimum"][0][1].as_str().unwrap();
    assert!(why.contains("container is paused"), "{first}");
    assert!(first.get("replaced").is_none(), "{first}");

    fixture.forget_calls();
    let second = fixture.ok(&["env", "up"]);
    assert_eq!(
        second["kept_below_minimum"],
        serde_json::json!([[cheap, "destroy_failed (mid transition)"]])
    );
    assert_eq!(fixture.changes(), Vec::<String>::new());
}
