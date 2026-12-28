//! What `broker advanced gates` prints and refuses, action by action.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

mod common;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");

const PASSING: &str = "[[gate]]\nname = \"quick\"\ncommand = \"true\"\ncost = 1\n";

const MIXED: &str = "[[gate]]\nname = \"quick\"\ncommand = \"true\"\ncost = 1\n\n[[gate]]\nname = \"docs\"\ncommand = \"echo broke; exit 1\"\ncost = 2\ntriggers = [\"docs/**\"]\ncache = false\ntimeout_seconds = 30\n\n[[gate]]\nname = \"manual\"\ncommand = \"true\"\ncost = 3\nexplicit_only = true\n";

const ONLY_DOCS: &str = "[[gate]]\nname = \"docs\"\ncommand = \"true\"\ntriggers = [\"docs/**\"]\n";

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn repository(gates: Option<&str>) -> common::FixtureRepository {
    let root = common::FixtureRepository::new();
    git(root.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();
    std::fs::write(
        root.path().join(".gitignore"),
        "/.aethyme/*\n!/.aethyme/config.toml\n!/.aethyme/gates.toml\n",
    )
    .unwrap();
    std::fs::write(
        root.path().join(".aethyme/config.toml"),
        "[graph]\nauthority='disabled'\n",
    )
    .unwrap();
    if let Some(gates) = gates {
        std::fs::write(root.path().join(".aethyme/gates.toml"), gates).unwrap();
    }
    git(root.path(), &["add", "-A"]);
    git(root.path(), &["commit", "-qm", "fixture"]);
    root
}

fn command(root: &common::FixtureRepository, args: &[&str]) -> Command {
    let mut full = vec!["advanced", "gates"];
    full.extend_from_slice(args);
    let mut command = common::broker_cli_for_fixture(CLI, &full, root.path());
    command.current_dir(root.path());
    command
}

fn run(root: &common::FixtureRepository, args: &[&str]) -> Output {
    command(root, args).output().unwrap()
}

fn pre_push(root: &common::FixtureRepository, args: &[&str], input: &str) -> Output {
    let mut child = command(root, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

fn succeeded(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    stdout(&output)
}

fn value(output: Output) -> Value {
    serde_json::from_str(&succeeded(output)).unwrap()
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

fn short(value: &Value) -> String {
    text(value)[..12].to_string()
}

fn joined(triggers: &Value) -> String {
    let triggers: Vec<String> = triggers.as_array().unwrap().iter().map(text).collect();
    if triggers.is_empty() {
        "always".into()
    } else {
        triggers.join(", ")
    }
}

fn timeout(seconds: &Value) -> String {
    seconds
        .as_u64()
        .map_or_else(|| "unbounded".into(), |seconds| format!("{seconds}s"))
}

/// Gate name, status and tree of each outcome row; durations vary.
fn rows(printed: &str) -> Vec<(String, String, bool)> {
    printed
        .lines()
        .filter(|line| line.contains(" (tree "))
        .map(|line| {
            let mut words = line.split_whitespace();
            (
                words.next().unwrap().to_string(),
                words.next().unwrap().to_string(),
                line.contains("(cached) "),
            )
        })
        .collect()
}

#[test]
fn missing_or_conflicting_arguments_are_refused_in_order() {
    let root = repository(Some(PASSING));
    let both = "gates scope requires --base <ref> and --head <ref>";
    let doctor = "gates doctor accepts --probe, --only <gate>, and --json; it does not use session, --all, or --no-cache";
    let cases: &[(&[&str], &str)] = &[
        (
            &[],
            "gates requires an action: incidents, draft, validate, doctor, manifest, scope, affected, semantic, run, or pre-push",
        ),
        (
            &["doctor", "extra", "--all"],
            "gates doctor does not accept positional arguments",
        ),
        (&["doctor", "--all", "--only", "quick"], doctor),
        (&["doctor", "--no-cache"], doctor),
        (&["doctor", "--session", "1"], doctor),
        (
            &["doctor", "--only", "quick"],
            "gates doctor --only <gate> requires --probe",
        ),
        (&["scope"], both),
        (&["scope", "--head", "HEAD"], both),
        (&["scope", "--base", "HEAD"], both),
        (&["affected"], "gates affected requires --session <id>"),
        (&["semantic"], "gates semantic requires --session <id>"),
        (&["run"], "gates run requires --session <id> (or --all)"),
        (
            &["run", "--all", "--session", "1"],
            "gates run takes --session <id> or --all, not both",
        ),
        (
            &["pre-push", "--all"],
            "gates pre-push does not take --session or --all; it always validates the complete pushed tree",
        ),
        (
            &["pre-push"],
            "gates pre-push requires Git's <remote-name> argument",
        ),
        (
            &["pre-push", "a", "b", "c"],
            "gates pre-push takes only Git's <remote-name> and optional <remote-url> arguments",
        ),
        (
            &["bogus"],
            "unknown gates action \"bogus\" — expected incidents, draft, validate, manifest, scope, affected, semantic, run, or pre-push",
        ),
    ];
    for (args, message) in cases {
        let output = run(&root, args);
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert_eq!(stdout(&output), "");
        assert!(
            stderr(&output).ends_with(&format!("Error: {message}\n")),
            "expected {message:?}, got {:?}",
            stderr(&output)
        );
    }
}

#[test]
fn draft_reports_one_check_as_text_and_json() {
    let root = repository(Some(PASSING));
    assert_eq!(
        succeeded(run(&root, &["draft"])),
        "pass     .aethyme/gates.toml present (never overwritten)\n"
    );
    let report = value(run(&root, &["draft", "--json"]));
    assert_eq!(report["checks"][0]["id"], "gates.draft");

    let empty = repository(None);
    assert_eq!(
        succeeded(run(&empty, &["draft"])),
        "warn     no manifests recognized — define .aethyme/gates.toml yourself; until then the broker runs conflict-only (no verification)\n"
    );
}

#[test]
fn validate_and_manifest_print_every_gate() {
    let root = repository(Some(MIXED));
    let gates = value(run(&root, &["validate", "--json"]));
    let mut expected = "gates.toml OK — 3 gate(s), cheap-first:\n".to_string();
    for gate in gates.as_array().unwrap() {
        let triggers = joined(&gate["triggers"]);
        expected.push_str(&format!(
            "  [{}] {} — {} (triggers: {triggers}{}{}; timeout: {}; resources: 0; definition: {})\n",
            gate["cost"],
            text(&gate["name"]),
            text(&gate["command"]),
            if gate["explicit_only"] == true {
                "; explicit only"
            } else {
                ""
            },
            if gate["cache"] == true {
                ""
            } else {
                "; cache: off"
            },
            timeout(&gate["timeout_seconds"]),
            short(&gate["definition_hash"]),
        ));
    }
    assert_eq!(succeeded(run(&root, &["validate"])), expected);

    let head = git(root.path(), &["rev-parse", "HEAD"]);
    let report = value(run(&root, &["manifest", "--json"]));
    assert_eq!(report["policy_head_sha"], head);
    let manifest = &report["manifest"];
    let mut expected = format!(
        "Gate scope manifest {} at {}\n  schema: {}\n  gates: 3\n  semantic suggestions enforced: false\n  graph integrity: disabled (policy {})\n",
        short(&manifest["manifest_sha256"]),
        &head[..12],
        manifest["schema_version"],
        short(&manifest["graph_integrity"]["policy_sha256"]),
    );
    for gate in manifest["gates"].as_array().unwrap() {
        expected.push_str(&format!(
            "  [{}] {} (triggers: {}; cache: {}; timeout: {}; resources: 0)\n",
            gate["cost"],
            text(&gate["name"]),
            joined(&gate["triggers"]),
            if gate["cache"] == true {
                "use"
            } else {
                "disabled"
            },
            timeout(&gate["timeout_seconds"]),
        ));
    }
    assert_eq!(succeeded(run(&root, &["manifest"])), expected);
}

#[test]
fn scope_lists_the_gates_selected_between_two_commits() {
    let root = repository(Some(MIXED));
    let base = git(root.path(), &["rev-parse", "HEAD"]);
    std::fs::create_dir_all(root.path().join("docs")).unwrap();
    std::fs::write(root.path().join("docs/a.md"), "a\n").unwrap();
    git(root.path(), &["add", "docs"]);
    git(root.path(), &["commit", "-qm", "docs"]);
    let args = ["scope", "--base", &base, "--head", "HEAD"];
    let report = value(run(&root, &[&args[..], &["--json"]].concat()));
    let header = format!(
        "Gate scope {}..{} (manifest {})\n  changed paths: 1\n  graph integrity: disabled (policy {})\n",
        short(&report["base_sha"]),
        short(&report["head_sha"]),
        short(&report["manifest_sha256"]),
        short(&report["graph_integrity"]["policy_sha256"]),
    );
    assert_eq!(
        succeeded(run(&root, &args)),
        format!(
            "{header}  selected gates:\n    quick (always)\n    docs (docs/a.md)\n  semantic suggestions: advisory, not included\n"
        )
    );

    let none = repository(Some(ONLY_DOCS));
    let printed = succeeded(run(&none, &["scope", "--base", "HEAD", "--head", "HEAD"]));
    assert!(
        printed
            .ends_with("  selected gates: none\n  semantic suggestions: advisory, not included\n"),
        "{printed}"
    );
}

#[test]
fn session_actions_report_the_selected_gates_and_their_outcomes() {
    let root = repository(Some(MIXED));
    let session = common::open_fixture_repository_broker(&root)
        .unwrap()
        .start_worktree("gates", None)
        .unwrap();
    let id = session.id.to_string();
    let worktree = Path::new(&session.worktree_path);
    std::fs::create_dir_all(worktree.join("docs")).unwrap();
    std::fs::write(worktree.join("docs/a.md"), "a\n").unwrap();
    git(worktree, &["add", "docs"]);
    git(worktree, &["commit", "-qm", "docs"]);

    assert_eq!(
        succeeded(run(&root, &["affected", "--session", &id])),
        "quick  (always runs)\ndocs  (triggered by docs/a.md)\n"
    );
    let advice = succeeded(run(&root, &["semantic", "--session", &id]));
    assert!(
        advice.starts_with(&format!(
            "Semantic gate selection: advisory only\n  session: {id}\n  enforced by this command: no\n  changed files: docs/a.md\n"
        )),
        "{advice}"
    );
    let report = value(run(&root, &["semantic", "--session", &id, "--json"]));
    assert_eq!(report["session_id"], session.id);

    let failed = run(&root, &["run", "--session", &id]);
    assert_eq!(failed.status.code(), Some(1), "{}", stderr(&failed));
    let outcomes = rows(&stdout(&failed));
    assert_eq!(
        outcomes[0],
        ("quick".to_string(), "pass".to_string(), false)
    );
    assert_eq!(outcomes[1].0, "docs");
    assert!(outcomes[1].1.starts_with("fail"), "{outcomes:?}");
    assert!(
        stderr(&failed).contains("gate docs output (last 1 line(s)):\n  broke\n"),
        "{}",
        stderr(&failed)
    );
    assert!(stderr(&failed).ends_with("Error: one or more gates did not pass\n"));

    let passed = succeeded(run(&root, &["run", "--session", &id, "--only", "quick"]));
    assert_eq!(
        rows(&passed),
        [("quick".to_string(), "pass".to_string(), true)]
    );
    let rerun = succeeded(run(
        &root,
        &["run", "--session", &id, "--only", "quick", "--no-cache"],
    ));
    assert_eq!(
        rows(&rerun),
        [("quick".to_string(), "pass".to_string(), false)]
    );
}

#[test]
fn a_session_that_triggers_nothing_says_so() {
    let root = repository(Some(ONLY_DOCS));
    let session = common::open_fixture_repository_broker(&root)
        .unwrap()
        .start_worktree("nothing", None)
        .unwrap();
    let id = session.id.to_string();
    assert_eq!(
        succeeded(run(&root, &["affected", "--session", &id])),
        "No gates affected by this session's diff.\n"
    );
    assert_eq!(
        succeeded(run(&root, &["run", "--session", &id])),
        "No gates affected — nothing to run.\n"
    );
}

#[test]
fn run_all_stops_at_the_first_gate_that_fails() {
    let root = repository(Some(MIXED));
    let failed = run(&root, &["run", "--all"]);
    assert_eq!(failed.status.code(), Some(1), "{}", stderr(&failed));
    let names: Vec<String> = rows(&stdout(&failed))
        .into_iter()
        .map(|row| row.0)
        .collect();
    // Cheap-first, and a failure stops the gates after it.
    assert_eq!(names, ["quick", "docs"]);
    assert!(stderr(&failed).contains("  broke\n"), "{}", stderr(&failed));
    assert!(stderr(&failed).ends_with("Error: one or more gates did not pass\n"));

    let only = succeeded(run(
        &root,
        &["run", "--all", "--only", "quick", "--no-cache"],
    ));
    assert_eq!(
        rows(&only),
        [("quick".to_string(), "pass".to_string(), false)]
    );
}

#[test]
fn pre_push_reports_verification_deletion_and_failure() {
    let zero = "0".repeat(40);
    let root = repository(Some(PASSING));
    let head = git(root.path(), &["rev-parse", "HEAD"]);
    let update = format!("refs/heads/main {head} refs/heads/main {zero}\n");
    let printed = succeeded(pre_push(&root, &["pre-push", "origin"], &update));
    assert_eq!(
        rows(&printed),
        [("quick".to_string(), "pass".to_string(), false)]
    );
    assert!(
        printed.ends_with(&format!(
            "Pre-push: verified {} for 1 ref update(s) to origin.\n",
            &head[..12]
        )),
        "{printed}"
    );
    let deletion = format!("(delete) {zero} refs/heads/old {head}\n");
    assert_eq!(
        succeeded(pre_push(&root, &["pre-push", "origin"], &deletion)),
        "Pre-push: deletion-only update; no content gates required.\n"
    );

    let failing = repository(Some(MIXED));
    let head = git(failing.path(), &["rev-parse", "HEAD"]);
    let update = format!("refs/heads/main {head} refs/heads/main {zero}\n");
    let failed = pre_push(&failing, &["pre-push", "origin"], &update);
    assert_eq!(failed.status.code(), Some(1), "{}", stderr(&failed));
    assert!(stdout(&failed).contains("Pre-push: verified "));
    assert!(
        stderr(&failed).ends_with(
            "Error: one or more pre-push gates did not pass; failed gate names and bounded output are shown above\n"
        ),
        "{}",
        stderr(&failed)
    );
}
