//! What the read-only verbs print, text and JSON, and what they refuse.

use std::time::{SystemTime, UNIX_EPOCH};

use super::fixture::{COMPOSE, Fixture, STACK};

/// stdout of a command that must exit with `code`.
fn text(fixture: &Fixture, args: &[&str], code: i32) -> String {
    let output = fixture.run(args);
    assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn database(fixture: &Fixture) -> rusqlite::Connection {
    rusqlite::Connection::open(fixture.state.join("environments.db")).unwrap()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[test]
fn status_and_list_on_a_host_with_nothing_recorded() {
    let fixture = Fixture::new(COMPOSE);
    let status = text(&fixture, &["env", "status"], 0);
    assert!(
        status.starts_with("no environments for this worktree\nsupervisor: "),
        "{status}"
    );
    assert_eq!(
        text(&fixture, &["env", "list"], 0),
        "no environments recorded\n"
    );
    let value = fixture.ok(&["env", "status"]);
    assert_eq!(value["schema"], "aethyme.env-status/v1");
    assert_eq!(value["environments"], serde_json::json!([]));
    assert_eq!(value["inferred_minimum"], "stack");
    let list = fixture.ok(&["env", "list", "--all"]);
    assert_eq!(list["schema"], "aethyme.env-list/v1");
    assert_eq!(list["scope"], "host");
    for args in [
        ["env", "status", "e-unknown"].as_slice(),
        ["env", "history", "e-unknown"].as_slice(),
        ["env", "logs", "e-unknown"].as_slice(),
    ] {
        let refused = fixture.refused(args, 3, "not_found");
        assert_eq!(refused["message"], "no environment e-unknown");
        assert_eq!(
            refused["next_action"],
            "run `aethyme env list --all` to see recorded environments"
        );
    }
    for args in [["env", "history"], ["env", "logs"]] {
        fixture.refused(&args, 2, "usage");
    }
}

#[test]
fn status_prints_each_component_its_last_error_and_what_is_below_the_minimum() {
    let fixture = Fixture::new(COMPOSE);
    let up = fixture.ok(&["env", "up"]);
    let id = up["env_id"].as_str().unwrap();
    let namespace = up["namespace"].as_str().unwrap();
    let line = format!(
        "  {id}  {:<15} profile stack, namespace {namespace}\n",
        "active"
    );
    let all = text(&fixture, &["env", "status"], 0);
    assert!(
        all.starts_with(&format!(
            "1 environment(s) for this worktree:\n{line}supervisor: "
        )),
        "{all}"
    );
    let one = text(&fixture, &["env", "status", id], 0);
    assert!(
        one.starts_with(&format!(
            "{line}    {:<12} {:<10} running (attempt 0)\n",
            "stack", "compose"
        )),
        "{one}"
    );
    assert!(!one.contains("last error"), "{one}");

    fixture.fail("compose-stop", "daemon is busy");
    fixture.refused(&["env", "park", id], 1, "engine_error");
    let failed = text(&fixture, &["env", "status", id], 0);
    let error = failed
        .lines()
        .find(|line| line.starts_with("  last error: "))
        .unwrap_or_else(|| panic!("{failed}"));
    assert!(error.contains("daemon is busy"), "{error}");
}

#[test]
fn status_advises_on_an_environment_below_what_the_changes_need() {
    let fixture = Fixture::new(STACK);
    let id = fixture.up(&[]);
    fixture.write("db/schema.sql", "one\n");
    let value = fixture.ok(&["env", "status"]);
    assert_eq!(value["inferred_minimum"], "big");
    assert_eq!(value["below_inferred_minimum"], serde_json::json!([id]));
    let out = text(&fixture, &["env", "status"], 0);
    assert!(
        out.contains(&format!(
            "advisory: {id} (box) is below the inferred minimum big; `aethyme env up` replaces it\n"
        )),
        "{out}"
    );
}

#[test]
fn list_keeps_to_the_repository_unless_all_and_shows_recent_memory_only() {
    let fixture = Fixture::new(COMPOSE);
    let id = fixture.up(&[]);
    let other = fixture.root().join("other");
    std::fs::create_dir_all(&other).unwrap();
    fixture.git(&["init", "-q", &other.to_string_lossy()]);
    let elsewhere = fixture.ok_in(&other, &["env", "list"]);
    assert_eq!(elsewhere["scope"], "repository");
    assert_eq!(elsewhere["environments"], serde_json::json!([]));
    let everywhere = fixture.ok_in(&other, &["env", "list", "--all"]);
    assert_eq!(everywhere["environments"][0]["env_id"], id.as_str());
    assert!(everywhere["environments"][0]["memory"].is_null());

    let store = database(&fixture);
    let sample = |at: i64, method: &str| {
        store
            .execute(
                "INSERT INTO environment_samples
                   (env_id, repository, profile, at, bytes, cpu_pct, method)
                 SELECT env_id, repository, profile, ?2, 4096, 1.5, ?3
                 FROM environments WHERE env_id = ?1",
                rusqlite::params![id, at, method],
            )
            .unwrap()
    };
    let memory = || fixture.ok(&["env", "list"])["environments"][0]["memory"].clone();
    for (at, method, shown) in [
        (now_ms(), "engine", true),
        (now_ms() - 3_600_000, "engine", false),
        (now_ms(), "none", false),
    ] {
        assert_eq!(sample(at, method), 1);
        assert_eq!(!memory().is_null(), shown, "{method} at {at}");
    }
}

#[test]
fn history_prints_one_line_per_transition() {
    let fixture = Fixture::new(COMPOSE);
    let id = fixture.up(&[]);
    fixture.ok(&["env", "down", &id]);
    let value = fixture.ok(&["env", "history", &id]);
    assert_eq!(value["schema"], "aethyme.env-history/v1");
    assert_eq!(value["env_id"], id.as_str());
    let expected: String = value["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            format!(
                "  #{} {} {} -> {} ({}, by {})\n",
                t["seq"],
                t["at"],
                t["from"].as_str().unwrap_or("-"),
                t["to"].as_str().unwrap(),
                t["reason"].as_str().unwrap(),
                t["actor"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(text(&fixture, &["env", "history", &id], 0), expected);
    assert!(expected.contains(" - -> planned ("), "{expected}");
    assert!(
        expected.contains("-> destroyed (destroyed, by env down)\n"),
        "{expected}"
    );
    let limited = text(&fixture, &["env", "history", &id, "--limit", "1"], 0);
    assert_eq!(limited.lines().count(), 1, "{limited}");
}

#[test]
fn logs_show_the_run_log_and_every_hook_phase_that_wrote() {
    let chatty = COMPOSE.replace(
        "echo provision-extra >>",
        "echo from-the-hook; echo provision-extra >>",
    );
    let fixture = Fixture::new(&chatty);
    let id = fixture.up(&["--component", "extra"]);
    let phases = |value: &serde_json::Value| -> Vec<String> {
        value["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|log| {
                format!(
                    "{} {}",
                    log["component"].as_str().unwrap(),
                    log["phase"].as_str().unwrap()
                )
            })
            .collect()
    };
    let all = fixture.ok(&["env", "logs", &id]);
    assert_eq!(all["schema"], "aethyme.env-logs/v1");
    assert_eq!(phases(&all), ["stack run", "extra run", "extra provision"]);
    let one = fixture.ok(&["env", "logs", &id, "extra", "--phase", "provision"]);
    assert_eq!(phases(&one), ["extra provision"]);
    let path = one["logs"][0]["path"].as_str().unwrap().to_string();
    let lines: Vec<&str> = one["logs"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap())
        .collect();
    assert!(lines.contains(&"from-the-hook"), "{one}");
    let mut expected = format!("== extra provision ({path})\n");
    for line in &lines {
        expected.push_str(line);
        expected.push('\n');
    }
    for extra in [[].as_slice(), ["--run", "last"].as_slice()] {
        let mut args = vec!["env", "logs", id.as_str(), "extra", "--phase", "provision"];
        args.extend_from_slice(extra);
        assert_eq!(text(&fixture, &args, 0), expected);
    }
    let tail = fixture.ok(&[
        "env",
        "logs",
        &id,
        "extra",
        "--phase",
        "provision",
        "--tail",
        "1",
    ]);
    assert_eq!(
        tail["logs"][0]["lines"],
        serde_json::json!([lines.last().unwrap()])
    );
    let refused = fixture.refused(&["env", "logs", &id, "nosuch"], 2, "unknown_component");
    assert_eq!(refused["next_action"], "pass one of: stack, extra");
}

#[test]
fn validate_prints_each_problem_and_counts_them() {
    let fixture = Fixture::new(COMPOSE);
    assert_eq!(
        text(&fixture, &["env", "validate"], 0),
        ".aethyme/environments.toml: valid (1 profile: stack)\n"
    );
    fixture.write(".aethyme/environments.toml", STACK);
    assert_eq!(
        text(&fixture, &["env", "validate"], 0),
        ".aethyme/environments.toml: valid (3 profiles: none, box, big)\n"
    );
    fixture.write(
        ".aethyme/environments.toml",
        &STACK.replace("default_profile = \"box\"", "default_profile = \"zz\""),
    );
    let out = text(&fixture, &["env", "validate"], 4);
    assert!(
        out.starts_with(".aethyme/environments.toml: [field default_profile] default_profile \"zz\" is not a declared profile (unknown_profile); fix: name a declared profile\n"),
        "{out}"
    );
    assert!(out.ends_with("\n1 problem found\n"), "{out}");

    fixture.write(".aethyme/environments.toml", "schema = \n");
    let value = fixture.json(&["env", "validate"]).1;
    assert_eq!(value["valid"], false);
    assert_eq!(value["diagnostics"][0]["line"], 1, "{value}");
    assert_eq!(value["profiles"], serde_json::json!([]));

    fixture.write(".aethyme/environments.toml", COMPOSE);
    let host = fixture.state.join("environments.toml");
    std::fs::write(&host, "bogus = 1\n").unwrap();
    let (code, value) = fixture.json(&["env", "validate"]);
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["diagnostics"].as_array().unwrap().len(), 1, "{value}");
    std::fs::remove_file(&host).unwrap();
    std::fs::create_dir(&host).unwrap();
    let refused = fixture.refused(&["env", "validate"], 6, "io_error");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .starts_with("host settings: "),
        "{refused}"
    );
}

#[test]
fn a_verb_needs_a_checkout_with_an_environments_file() {
    let fixture = Fixture::new(COMPOSE);
    let outside = fixture.root().join("home");
    let (code, value) = fixture.json_in(&outside, &["env", "validate"]);
    assert_eq!((code, value["code"].as_str()), (6, Some("not_a_checkout")));
    let repo = fixture.repo.to_string_lossy().into_owned();
    let value = fixture.ok_in(&outside, &["env", "validate", "--repo", &repo]);
    assert_eq!(value["valid"], true);

    std::fs::remove_file(fixture.repo.join(".aethyme/environments.toml")).unwrap();
    let refused = fixture.refused(&["env", "validate"], 3, "not_configured");
    assert_eq!(
        refused["message"],
        ".aethyme/environments.toml does not exist in this checkout"
    );
}

#[test]
fn plan_says_when_the_host_has_nothing_reserved_and_when_it_is_full() {
    let one_slot = COMPOSE.replace("limit = 8", "limit = 1");
    let fixture = Fixture::new(&one_slot);
    let value = fixture.ok(&["env", "plan"]);
    assert_eq!(value["host_state"], "absent");
    assert_eq!(value["start_order"], serde_json::json!(["stack"]));
    assert!(value["plans"]["reservation"].is_null(), "{value}");
    let pool = &value["pool"];
    let expected = format!(
        "environment {} (profile stack, rank 0, 1 unit)\n  \
         pool: envs (Repository scope, limit 1, lease pool {})\n  \
         snapshot: {}\n  start order:\n    stack (compose)\n  \
         host plan: unknown (no host resource state yet; nothing has been reserved on this host)\n",
        value["env_id"].as_str().unwrap(),
        pool["lease_pool"].as_str().unwrap(),
        value["snapshot_digest"].as_str().unwrap(),
    );
    assert_eq!(text(&fixture, &["env", "plan"], 0), expected);

    let second = fixture.worktree("second");
    fixture.up(&[]);
    let free = text(&fixture, &["env", "plan"], 0);
    assert!(free.contains("\n  reservation: available ("), "{free}");
    let full = fixture.run_in(&second, &["env", "plan"]);
    let full = String::from_utf8_lossy(&full.stdout);
    assert!(full.contains("\n  capacity: blocked ("), "{full}");

    let refused = fixture.refused(&["env", "plan", "--profile", "zz"], 2, "unknown_profile");
    assert_eq!(refused["next_action"], "pass --profile with one of: stack");
    fixture.write(".aethyme/environments.toml", "schema = 9\n");
    let refused = fixture.refused(&["env", "plan"], 4, "invalid_environments_file");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .starts_with("1 validation problem(s); first: .aethyme/environments.toml"),
        "{refused}"
    );
}

#[test]
fn plan_prints_each_components_port_and_order() {
    let fixture = Fixture::new(
        "schema = 1\n[[profiles]]\nname = \"p\"\n\
         [[profiles.components]]\nname = \"db\"\nruntime = \"hooks\"\nprovision = \"true\"\ndestroy = \"true\"\n\
         [[profiles.components]]\nname = \"api\"\nruntime = \"process\"\nlisten = true\nstart = \"true\"\ndepends_on = [\"db\"]\n",
    );
    let out = text(&fixture, &["env", "plan"], 0);
    assert!(out.starts_with("environment "), "{out}");
    assert!(out.contains("(profile p, rank 0, 0 units)\n"), "{out}");
    assert!(
        out.contains(
            "  start order:\n    db (hooks)\n    api (process), port port_api, after db\n"
        ),
        "{out}"
    );
}

#[test]
fn infer_prints_the_rules_that_fired_and_the_paths_none_matched() {
    let fixture = Fixture::new(STACK);
    fixture.write("db/schema.sql", "one\n");
    fixture.write("notes.txt", "n\n");
    let value = fixture.ok(&["env", "infer"]);
    assert_eq!(value["schema"], "aethyme.env-infer/v1");
    assert_eq!(value["inference"]["minimum"], "big");
    assert_eq!(
        text(&fixture, &["env", "infer"], 0),
        "minimum profile: big (2 changed path(s))\n  \
         rule schema -> big: db/schema.sql\n  unmatched: notes.txt\n"
    );
    assert_eq!(
        text(&fixture, &["env", "infer", "--range", "HEAD"], 0),
        format!("1 commit(s) in HEAD\n  {:<16} {:>6}\n", "box", 1)
    );
    fixture.git(&["add", "-A"]);
    fixture.git(&["commit", "-qm", "schema"]);
    assert_eq!(
        text(&fixture, &["env", "infer", "--range", "HEAD~1..HEAD"], 0),
        format!(
            "1 commit(s) in HEAD~1..HEAD\n  {:<16} {:>6}  (most often: schema)\n",
            "big", 1
        )
    );
    let ranged = fixture.ok(&["env", "infer", "--range", "HEAD"]);
    assert_eq!(ranged["report"]["commits"], 2, "{ranged}");
    fixture.refused(&["env", "infer", "--range", "nope"], 6, "io_error");
}

#[test]
fn routes_list_a_static_components_directory() {
    let environments = "schema = 1\n[[profiles]]\nname = \"p\"\n\
         [[profiles.components]]\nname = \"web\"\nruntime = \"static\"\nserve_dir = \"dist\"\nroute = true\n";
    let fixture = Fixture::new(environments);
    let header = "proxy: http://127.0.0.1:0 (Host header selects the route)\n";
    assert_eq!(
        text(&fixture, &["env", "routes"], 0),
        format!("{header}no routes\n")
    );
    fixture.write("dist/index.html", "<p>hi</p>\n");
    let id = fixture.up(&[]);
    let value = fixture.ok(&["env", "routes"]);
    assert_eq!(value["schema"], "aethyme.env-routes/v1");
    let routes = value["routes"].as_array().unwrap();
    assert!(!routes.is_empty(), "{value}");
    let out = text(&fixture, &["env", "routes"], 0);
    assert!(out.starts_with(header), "{out}");
    for route in routes {
        assert_eq!(route["env_id"], id.as_str());
        let line = format!(
            "  {:<48} {id} active static {}\n",
            route["host"].as_str().unwrap(),
            route["static_dir"].as_str().unwrap()
        );
        assert!(out.contains(&line), "{line:?} in {out}");
    }
}

#[test]
fn supervise_ensure_reports_the_supervisor_or_why_none_started() {
    let blocked = Fixture::new(COMPOSE);
    let refused = blocked.refused(&["env", "supervise", "--ensure"], 6, "io_error");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .starts_with("start supervisor: "),
        "{refused}"
    );

    let free = Fixture::bare(COMPOSE);
    let started = free.ok(&["env", "supervise", "--ensure"]);
    assert_eq!(started["schema"], "aethyme.env-supervise/v1");
    assert!(started["supervisor"]["pid"].is_number(), "{started}");
}

#[test]
fn a_command_line_that_is_wrong_says_how() {
    let fixture = Fixture::new(COMPOSE);
    let usage = text(&fixture, &["env"], 2);
    assert!(
        usage.starts_with("aethyme env — declared runnable environments per worktree"),
        "{usage}"
    );
    for args in [
        ["env", "help"].as_slice(),
        ["env", "status", "--help"].as_slice(),
        ["env", "down", "e-1", "-h"].as_slice(),
    ] {
        assert_eq!(text(&fixture, args, 0), usage);
    }
    fixture.refused(&["env", "frob"], 2, "unknown_subcommand");
    for (args, message) in [
        (
            ["env", "up", "--wait", "0"].as_slice(),
            "--wait needs a number from 1 to 10000",
        ),
        (
            &["env", "up", "--recreate"],
            "--recreate needs a component name",
        ),
        (
            &["env", "up", "--component"],
            "--component needs a component name",
        ),
        (&["env", "up", "--profile"], "--profile needs a name"),
        (&["env", "up", "--reason"], "--reason needs text"),
        (
            &["env", "pin", "--for", "59"],
            "--for needs seconds from 60 to 86400",
        ),
        (
            &["env", "prebuild", "--name"],
            "--name needs a prebuild name",
        ),
        (
            &["env", "calibrate", "--ram-fraction", "0"],
            "--ram-fraction needs a number in (0, 1]",
        ),
        (
            &["env", "infer", "--range"],
            "--range needs a revision range",
        ),
        (&["env", "logs", "--phase"], "--phase needs a phase"),
        (
            &["env", "logs", "--phase", "zz"],
            "--phase \"zz\": pass run or one of ",
        ),
        (
            &["env", "logs", "--run", "first"],
            "--run first: only `last` is supported",
        ),
        (
            &["env", "logs", "--run"],
            "--run <missing>: only `last` is supported",
        ),
        (
            &["env", "history", "--limit", "x"],
            "--limit needs a number from 1 to 10000",
        ),
        (&["env", "list", "--repo"], "--repo needs a path"),
        (
            &["env", "status", "a", "b"],
            "unexpected argument \"b\" for env status",
        ),
        (
            &["env", "up", "--force"],
            "unexpected argument \"--force\" for env up",
        ),
    ] {
        // `--json` goes first: parsing stops at the bad argument.
        let mut asked = args.to_vec();
        asked.insert(2, "--json");
        let output = fixture.run(&asked);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        let refused: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(refused["code"], "usage", "{args:?}");
        let found = refused["message"].as_str().unwrap();
        assert!(found.starts_with(message), "{args:?}: {found}");
    }
    let plain = fixture.run(&["env", "up", "--force"]);
    assert_eq!(
        String::from_utf8_lossy(&plain.stderr),
        "Error: unexpected argument \"--force\" for env up (usage)\nnext: run `aethyme env --help`\n"
    );
    assert!(plain.stdout.is_empty(), "{plain:?}");
}
