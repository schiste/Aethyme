//! What is refused, and that a refusal starts, stops and removes nothing.

use super::fixture::{COMPOSE, Fixture, STACK};

const REQUIRED: &str = "[environments]\nrequire_approval = true\n";

#[test]
fn a_file_that_does_not_validate_brings_nothing_up() {
    let fixture = Fixture::new(&STACK.replace("image = \"alpine:3.20\"\n", ""));
    for args in [
        ["env", "up"].as_slice(),
        ["env", "shared", "preview", "base"].as_slice(),
    ] {
        let refused = fixture.refused(args, 4, "invalid_environments_file");
        assert_eq!(
            refused["message"],
            ".aethyme/environments.toml has 2 validation problem(s)"
        );
        assert_eq!(
            refused["next_action"],
            "run `aethyme env validate` and fix every problem"
        );
    }
    assert_eq!(fixture.calls(), Vec::<String>::new());
    fixture.no_environment();
}

#[test]
fn a_profile_or_component_that_is_not_allowed_brings_nothing_up() {
    let fixture = Fixture::new(STACK);
    let unknown = fixture.refused(&["env", "up", "--profile", "huge"], 2, "unknown_profile");
    assert_eq!(unknown["message"], "profile \"huge\" is not declared");

    let lower = fixture.refused(
        &["env", "up", "--profile", "none"],
        3,
        "below_inferred_minimum",
    );
    assert_eq!(
        lower["next_action"],
        "use --profile box (or higher); if a rule is wrong, change [[rules]] in environments.toml"
    );

    for reason in [None, Some("  ")] {
        let mut args = vec!["env", "up", "--profile", "big"];
        if let Some(reason) = reason {
            args.extend(["--reason", reason]);
        }
        let higher = fixture.refused(&args, 2, "reason_required");
        assert_eq!(
            higher["message"],
            "profile big is above the inferred minimum box; say why"
        );
    }

    let component = fixture.refused(
        &["env", "up", "--component", "nosuch"],
        2,
        "unknown_component",
    );
    assert_eq!(
        component["message"],
        "profile box has no component \"nosuch\""
    );

    // With a change that fires a rule, the refusal names it and its paths.
    fixture.write("db/schema.sql", "one\n");
    let fired = fixture.refused(
        &["env", "up", "--profile", "box"],
        3,
        "below_inferred_minimum",
    );
    assert_eq!(
        fired["message"],
        "profile box is below the inferred minimum big; rules fired: schema -> big (db/schema.sql)"
    );
    assert_eq!(fixture.calls(), Vec::<String>::new());
    fixture.no_environment();
}

#[test]
fn unapproved_commands_start_and_stop_nothing() {
    let fixture = Fixture::new(COMPOSE);
    let env_id = fixture.up(&[]);
    fixture.commit(".aethyme/config.toml", REQUIRED);
    fixture.forget_calls();

    fixture.refused(
        &["env", "restart", &env_id],
        3,
        "environment_commands_not_approved",
    );
    assert_eq!(fixture.changes(), Vec::<String>::new());
    assert_eq!(fixture.phase(&env_id), "active");

    // Parking starts nothing, so it is not asked for.
    fixture.ok(&["env", "park", &env_id]);
    fixture.forget_calls();
    let ran = fixture.ran();
    fixture.refused(
        &["env", "wake", &env_id],
        3,
        "environment_commands_not_approved",
    );
    let exec = fixture.run(&["env", "exec", &env_id, "--", "touch", "ran-under-exec"]);
    assert_eq!(exec.status.code(), Some(3), "{exec:?}");
    let stderr = String::from_utf8_lossy(&exec.stderr);
    assert!(
        stderr.contains("\"code\":\"environment_commands_not_approved\""),
        "{stderr}"
    );
    assert!(!fixture.repo.join("ran-under-exec").exists());
    assert_eq!(fixture.changes(), Vec::<String>::new());
    assert_eq!(fixture.ran(), ran);
    assert_eq!(fixture.phase(&env_id), "parked");

    // Removing is never held back by an approval.
    fixture.ok(&["env", "down", &env_id]);
    fixture.forget_calls();
    fixture.refused(&["env", "up"], 3, "environment_commands_not_approved");
    assert_eq!(fixture.changes(), Vec::<String>::new());
    assert_eq!(fixture.containers(), Vec::<String>::new());
}

#[test]
fn a_command_line_that_is_incomplete_touches_no_environment() {
    let fixture = Fixture::new(COMPOSE);
    let env_id = fixture.up(&[]);
    fixture.forget_calls();

    for args in [
        ["env", "down"].as_slice(),
        ["env", "destroy", "--retry"].as_slice(),
        ["env", "park"].as_slice(),
        ["env", "wake"].as_slice(),
        ["env", "restart"].as_slice(),
        ["env", "touch"].as_slice(),
        ["env", "unpin"].as_slice(),
    ] {
        let refused = fixture.refused(args, 2, "usage");
        assert_eq!(refused["message"], "an environment id is required");
    }
    for extra in [
        [].as_slice(),
        ["--retry", "--abandon", "--reason", "x"].as_slice(),
        ["--retry", "--reason", "x"].as_slice(),
        ["--abandon"].as_slice(),
        ["--abandon", "--reason", " "].as_slice(),
    ] {
        let mut args = vec!["env", "destroy", env_id.as_str()];
        args.extend_from_slice(extra);
        let refused = fixture.refused(&args, 2, "usage");
        assert_eq!(
            refused["message"],
            "env destroy needs exactly one of --retry, or --abandon --reason <text>"
        );
    }
    for args in [
        ["env", "down", "e-unknown"].as_slice(),
        ["env", "touch", "e-unknown"].as_slice(),
        ["env", "unpin", "e-unknown"].as_slice(),
    ] {
        fixture.refused(args, 3, "not_found");
    }
    assert_eq!(fixture.changes(), Vec::<String>::new());
    assert_eq!(fixture.phase(&env_id), "active");
    assert_eq!(fixture.containers().len(), 1);
}

#[test]
fn exec_runs_nothing_when_it_is_refused() {
    let fixture = Fixture::new(COMPOSE);
    let env_id = fixture.up(&[]);
    let refusal = |args: &[&str]| {
        let output = fixture.run(args);
        let line = String::from_utf8_lossy(&output.stderr).trim().to_string();
        assert!(output.stdout.is_empty(), "{output:?}");
        let value: serde_json::Value = serde_json::from_str(line.lines().last().unwrap()).unwrap();
        (output.status.code().unwrap(), value)
    };
    for args in [
        ["env", "exec", env_id.as_str(), "touch", "ran"].as_slice(),
        ["env", "exec", "--", "touch", "ran"].as_slice(),
        ["env", "exec", env_id.as_str(), "--"].as_slice(),
        [
            "env",
            "exec",
            env_id.as_str(),
            "extra",
            "--",
            "touch",
            "ran",
        ]
        .as_slice(),
    ] {
        let (code, value) = refusal(args);
        assert_eq!(
            (code, value["code"].as_str()),
            (2, Some("usage")),
            "{value}"
        );
    }
    let (code, value) = refusal(&["env", "exec", "e-unknown", "--", "touch", "ran"]);
    assert_eq!(
        (code, value["code"].as_str()),
        (3, Some("not_found")),
        "{value}"
    );

    let (code, value) = refusal(&["env", "exec", &env_id, "--", "no-such-program-here"]);
    assert_eq!(
        (code, value["code"].as_str()),
        (6, Some("spawn_failed")),
        "{value}"
    );

    fixture.ok(&["env", "down", &env_id]);
    fixture.forget_calls();
    let (code, value) = refusal(&["env", "exec", &env_id, "--", "touch", "ran"]);
    assert_eq!(
        (code, value["code"].as_str()),
        (3, Some("wrong_phase")),
        "{value}"
    );
    assert_eq!(
        value["message"],
        format!("environment {env_id} is destroyed")
    );
    assert!(!fixture.repo.join("ran").exists());
    assert_eq!(fixture.changes(), Vec::<String>::new());
}

#[test]
fn restart_and_park_refuse_an_environment_in_the_wrong_phase() {
    let fixture = Fixture::new(COMPOSE);
    let env_id = fixture.up(&[]);
    fixture.ok(&["env", "park", &env_id]);
    fixture.forget_calls();
    let refused = fixture.refused(&["env", "restart", &env_id], 3, "not_active");
    assert_eq!(
        refused["next_action"],
        format!("run `aethyme env wake {env_id}` (or `aethyme env up`) first")
    );
    fixture.ok(&["env", "down", &env_id]);
    fixture.forget_calls();
    fixture.refused(&["env", "park", &env_id], 3, "wrong_phase");
    fixture.refused(&["env", "wake", &env_id], 3, "wrong_phase");
    assert_eq!(fixture.changes(), Vec::<String>::new());
}

#[test]
fn a_refused_pin_leaves_the_environment_unpinned() {
    let capped = COMPOSE.replace("schema = 1", "schema = 1\nmax_pin_seconds = 120");
    let fixture = Fixture::new(&capped);
    let env_id = fixture.up(&[]);
    let pin = |seconds: &'static str| {
        [
            "env",
            "pin",
            env_id.as_str(),
            "--for",
            seconds,
            "--reason",
            "demo",
        ]
    };

    for args in [
        ["env", "pin", env_id.as_str(), "--for", "60"].as_slice(),
        ["env", "pin", env_id.as_str(), "--reason", "demo"].as_slice(),
    ] {
        let refused = fixture.refused(args, 2, "usage");
        assert_eq!(
            refused["message"],
            "env pin needs --for <seconds> and --reason <text>"
        );
    }
    let repository = fixture.refused(&pin("121"), 2, "pin_too_long");
    assert_eq!(
        repository["message"],
        "env pin --for 121 exceeds the repository's max_pin_seconds (120) in .aethyme/environments.toml"
    );

    let host = fixture.state.join("environments.toml");
    std::fs::write(&host, "max_pin_seconds = 90\n").unwrap();
    let refused = fixture.refused(&pin("91"), 2, "pin_too_long");
    assert_eq!(
        refused["message"],
        "env pin --for 91 exceeds this host's max_pin_seconds (90)"
    );
    std::fs::write(&host, "max_pin_seconds = 59\n").unwrap();
    fixture.refused(&pin("60"), 3, "invalid_host_setting");
    std::fs::write(&host, "max_pin_seconds = \"90\"\n").unwrap();
    fixture.refused(&pin("60"), 3, "host_settings_invalid");
    std::fs::remove_file(&host).unwrap();
    std::fs::create_dir(&host).unwrap();
    fixture.refused(&pin("60"), 6, "host_settings_unreadable");
    std::fs::remove_dir(&host).unwrap();

    assert!(fixture.environment(&env_id)["pinned_until"].is_null());
    // The repository's own limit is allowed.
    let pinned = fixture.ok(&pin("120"));
    assert_eq!(pinned["schema"], "aethyme.env-pin/v1");
    assert_eq!(pinned["reason"], "demo");
    assert_eq!(
        fixture.environment(&env_id)["pinned_until"],
        pinned["pinned_until"]
    );
    let unpinned = fixture.ok(&["env", "unpin", &env_id]);
    assert!(unpinned["pinned_until"].is_null(), "{unpinned}");
    assert!(fixture.environment(&env_id)["pinned_until"].is_null());
}

/// Rewrite what the store says `component` started.
pub(crate) fn record_identity(fixture: &Fixture, env_id: &str, component: &str, identity: &str) {
    let store = rusqlite::Connection::open(fixture.state.join("environments.db")).unwrap();
    let changed = store
        .execute(
            "UPDATE environment_components SET identity_json = ?3
             WHERE env_id = ?1 AND component = ?2",
            rusqlite::params![env_id, component, identity],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

#[test]
fn an_identity_of_another_runtime_is_never_stopped() {
    for (profile, component) in [("big", "stack"), ("box", "box")] {
        for (verb, reason) in [
            ("park", "stop unproven"),
            ("restart", "restart stop unproven"),
        ] {
            let fixture = Fixture::new(STACK);
            let env_id = fixture.up(&["--profile", profile, "--reason", "test"]);
            record_identity(&fixture, &env_id, component, r#"{"kind":"none"}"#);
            let containers = fixture.containers();
            fixture.forget_calls();

            let mut args = vec!["env", verb, env_id.as_str()];
            if verb == "restart" {
                args.push(component);
            }
            let refused = fixture.refused(&args, 1, "identity_unproven");
            let message = refused["message"].as_str().unwrap();
            assert!(
                message.contains("does not belong to this runtime"),
                "{message}"
            );
            assert_eq!(
                fixture.changes(),
                Vec::<String>::new(),
                "{verb} {component}"
            );
            assert_eq!(fixture.containers(), containers);
            assert_eq!(fixture.phase(&env_id), "quarantined");
            let history = fixture.ok(&["env", "history", &env_id]);
            let last = history["transitions"].as_array().unwrap().last().unwrap();
            assert_eq!(last["reason"], reason, "{history}");
        }
    }
}
