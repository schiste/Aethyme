//! What `broker advanced leases` prints and refuses, action by action.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

mod common;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");

fn git(repo: &Path, args: &[&str]) {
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
}

struct Fixture {
    root: common::FixtureRepository,
    holder: i64,
    requester: i64,
}

impl Fixture {
    fn new() -> Self {
        let root = common::FixtureRepository::new();
        git(root.path(), &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/owned.rs"), "owned\n").unwrap();
        std::fs::write(root.path().join(".gitignore"), "/.aethyme/\n").unwrap();
        git(root.path(), &["add", "-A"]);
        git(root.path(), &["commit", "-qm", "init"]);
        // The routing export names the repository by its remote; nothing
        // contacts it.
        git(
            root.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://example.invalid/owner/repo.git",
            ],
        );
        let mut broker = common::open_fixture_repository_broker(&root).unwrap();
        let mut ids = Vec::new();
        for name in ["holder", "requester"] {
            let path: PathBuf = root.path().join(".aethyme/worktrees").join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            git(
                root.path(),
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    &format!("agent/{name}"),
                    path.to_str().unwrap(),
                    "main",
                ],
            );
            ids.push(broker.adopt(&path, None).unwrap().id);
        }
        drop(broker);
        Self {
            root,
            holder: ids[0],
            requester: ids[1],
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut full = vec!["advanced", "leases"];
        full.extend_from_slice(args);
        common::broker_cli_for_fixture(CLI, &full, self.root.path())
            .current_dir(self.root.path())
            .output()
            .unwrap()
    }

    fn claim(&self, session: i64, path: &str) -> Value {
        value(self.run(&["claim", path, "--session", &session.to_string(), "--json"]))
    }

    fn request_release(&self) -> Value {
        value(self.run(&[
            "request-release",
            "src/owned.rs",
            "--session",
            &self.requester.to_string(),
            "--reason",
            "needs it",
            "--json",
        ]))["requests"][0]
            .clone()
    }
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

fn refused(output: Output, message: &str) {
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert!(
        stderr(&output).ends_with(&format!("Error: {message}\n")),
        "expected {message:?}, got {:?}",
        stderr(&output)
    );
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

#[test]
fn missing_arguments_are_refused_in_order() {
    let root = tempfile::tempdir().unwrap();
    let cases: &[(&[&str], &str)] = &[
        (&["claim"], "claim requires a path"),
        (&["claim", "a"], "claim requires --session <id>"),
        (&["plan"], "plan requires at least one path"),
        (&["release"], "release requires a path"),
        (&["release", "a"], "release requires --session <id>"),
        (&["request-release"], "request-release requires a path"),
        (
            &["request-release", "a"],
            "request-release requires --session <id>",
        ),
        (&["ack", "x"], "ack requires a positive request id"),
        (&["ack", "0"], "ack requires a positive request id"),
        (&["ack", "1"], "ack requires --session <holder>"),
        (&["decline"], "decline requires a positive request id"),
        (&["decline", "1"], "decline requires --session <holder>"),
        (&["wait"], "wait requires a path"),
        (&["wait", "../x"], "wait requires --session <id>"),
        (
            &["steal"],
            "unknown leases action \"steal\" — expected claim, plan, explain, request-release, ack, decline, wait, export, or release",
        ),
    ];
    for (args, message) in cases {
        let mut full = vec!["advanced", "leases"];
        full.extend_from_slice(args);
        let output = common::broker_cli_for_fixture(CLI, &full, root.path())
            .current_dir(root.path())
            .output()
            .unwrap();
        refused(output, message);
    }
}

/// A write naming a session is guarded first, so these need a real one.
#[test]
fn a_missing_reason_is_refused_for_a_real_session() {
    let fixture = Fixture::new();
    let holder = fixture.holder.to_string();
    refused(
        fixture.run(&["request-release", "a", "--session", &holder]),
        "request-release requires --reason <why>",
    );
    refused(
        fixture.run(&["decline", "1", "--session", &holder]),
        "decline requires --reason <why>",
    );
}

#[test]
fn the_listing_prints_a_row_per_lease_and_can_be_scoped_to_a_session() {
    let fixture = Fixture::new();
    assert_eq!(succeeded(fixture.run(&[])), "No active leases.\n");
    fixture.claim(fixture.holder, "src/");
    fixture.claim(fixture.requester, "README.md");
    let printed = succeeded(fixture.run(&["--session", &fixture.holder.to_string()]));
    assert_eq!(
        printed,
        format!(
            "{:<4} {:<9} {:<21} PATH\n{:<4} {:<9} {:<21} src/\n",
            "SID", "KIND", "SCOPE", fixture.holder, "explicit", "recursive directory"
        )
    );
    let printed = succeeded(fixture.run(&["--session", &fixture.requester.to_string()]));
    assert!(
        printed.ends_with(&format!(
            "{:<4} {:<9} {:<21} README.md\n",
            fixture.requester, "explicit", "exact"
        )),
        "{printed}"
    );
    let missing = fixture.run(&["--session", "999"]);
    assert_eq!(missing.status.code(), Some(1), "{}", stderr(&missing));
    assert_eq!(stdout(&missing), "");
}

#[test]
fn claim_prints_scope_warnings_and_the_other_holder() {
    let fixture = Fixture::new();
    let holder = fixture.holder.to_string();
    let requester = fixture.requester.to_string();
    assert_eq!(
        succeeded(fixture.run(&["claim", "src/", "--session", &holder])),
        format!("Session {holder} claimed src/ as a recursive directory lease.\n")
    );
    let printed = succeeded(fixture.run(&["claim", "src/owned.rs", "--session", &requester]));
    assert!(
        printed.starts_with(&format!(
            "Session {requester} claimed src/owned.rs as a exact lease.\n  note: "
        )),
        "{printed}"
    );
    assert!(
        printed.contains(&format!("session {holder} (")),
        "{printed}"
    );

    let printed = succeeded(fixture.run(&["claim", "src", "--session", &holder]));
    assert!(
        printed.starts_with(&format!(
            "Session {holder} claimed src as a exact lease.\n  warning: "
        )),
        "{printed}"
    );
    let report = fixture.claim(fixture.holder, "src");
    assert_eq!(report["scope"], "exact");
    assert!(report["warning"].is_string(), "{report}");
}

#[test]
fn claiming_several_paths_prints_json_and_names_each_failure() {
    let fixture = Fixture::new();
    let holder = fixture.holder.to_string();
    let printed = value(fixture.run(&["claim", "a", "b", "--session", &holder]));
    assert_eq!(printed["session_id"], fixture.holder);
    assert_eq!(printed["atomic"], false);
    assert_eq!(printed["failures"], 0);
    assert_eq!(printed["claims"][1]["requested_path"], "b");

    let output = fixture.run(&["claim", "../x", "c", "--session", &holder]);
    assert_eq!(output.status.code(), Some(1));
    let printed: Value = serde_json::from_str(&stdout(&output)).unwrap();
    let error = text(&printed["claims"][0]["error"]);
    assert!(
        stderr(&output).ends_with(&format!("Error: 1 lease claim(s) failed: ../x: {error}\n")),
        "{}",
        stderr(&output)
    );
}

#[test]
fn plan_adds_coverage_only_for_a_session() {
    let fixture = Fixture::new();
    let holder = fixture.holder.to_string();
    fixture.claim(fixture.holder, "src/");
    let planned = value(fixture.run(&["plan", "src/owned.rs", "b.rs", "--json"]));
    assert!(planned.get("coverage").is_none(), "{planned}");
    assert!(planned["shared_edit_owners"].is_array());
    assert!(planned["coordination_history"].is_object());
    let planned = value(fixture.run(&[
        "plan",
        "src/owned.rs",
        "b.rs",
        "--session",
        &holder,
        "--json",
    ]));
    assert_eq!(planned["coverage"]["missing_count"], 1);
    let printed = succeeded(fixture.run(&["plan", "src/owned.rs", "b.rs", "--session", &holder]));
    assert!(
        printed.contains(&format!(
            "Lease coverage for session {holder}: 1 path(s) without an explicit note of intent (optional; editing needs none)\n"
        )),
        "{printed}"
    );
    assert!(
        printed.contains("  src/owned.rs — covered by recursive directory lease src/\n"),
        "{printed}"
    );
}

#[test]
fn export_prints_a_row_per_lease_and_reports_truncation() {
    let fixture = Fixture::new();
    let holder = fixture.holder.to_string();
    fixture.claim(fixture.holder, "a");
    fixture.claim(fixture.holder, "b");
    fixture.claim(fixture.requester, "a");
    let args = ["export", "--session", &holder, "--limit", "1"];
    let report = value(fixture.run(&[&args[..], &["--json"]].concat()));
    let lease = &report["leases"][0];
    let printed = succeeded(fixture.run(&args));
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(
        lines[0],
        format!(
            "Lease routing for {} (session {holder}, 1 of {} rows):",
            text(&report["repository"]["display_slug"]),
            report["total_matching"]
        )
    );
    assert_eq!(
        lines[1],
        format!(
            "  a [{} / {} / {}] routes=unrouted conflicts=s{}",
            text(&lease["path_kind"]),
            text(&lease["lease_kind"]),
            text(&lease["state"]),
            fixture.requester
        )
    );
    assert!(
        lines[2].starts_with("  truncated: increase --limit up to "),
        "{printed}"
    );
}

#[test]
fn release_requests_are_printed_answered_and_waited_for() {
    let fixture = Fixture::new();
    let holder = fixture.holder.to_string();
    let requester = fixture.requester.to_string();
    fixture.claim(fixture.holder, "src/owned.rs");

    let wait = |extra: &[&str]| {
        let mut args = vec!["wait", "src/owned.rs", "--session", &requester];
        args.extend_from_slice(extra);
        fixture.run(&args)
    };
    let output = wait(&["--timeout", "0"]);
    assert_eq!(output.status.code(), Some(12), "{}", stderr(&output));
    assert_eq!(stdout(&output), "src/owned.rs: timeout\n");

    // Long enough for one progress line, which names the holder.
    let output = wait(&["--timeout", "3"]);
    assert_eq!(output.status.code(), Some(12), "{}", stderr(&output));
    let progress = format!(
        "[coordination] still waiting for lease src/owned.rs: holder session {holder} owns src/owned.rs (lease age "
    );
    assert!(stderr(&output).contains(&progress), "{}", stderr(&output));

    let printed = succeeded(fixture.run(&[
        "request-release",
        "src/owned.rs",
        "--session",
        &requester,
        "--reason",
        "needs it",
    ]));
    let request = fixture.request_release();
    let id = text(&request["request_id"]);
    assert!(
        printed.starts_with(&format!(
            "Request {id}: session {requester} asked session {holder} to release src/owned.rs ["
        )),
        "{printed}"
    );
    assert!(
        printed.ends_with(
            "].\nThese requests are optional heads-ups: keep working in your own worktree and do not wait for a reply. The holder may ignore them, and a path lease never blocks your edits or submit. Coordinate with the holder only if you change the same lines.\n"
        ),
        "{printed}"
    );
    let printed = succeeded(fixture.run(&[
        "decline",
        &id,
        "--session",
        &holder,
        "--reason",
        "still editing",
    ]));
    assert_eq!(
        printed,
        format!("Request {id} is declined: src/owned.rs.\n")
    );
    let output = wait(&["--json"]);
    assert_eq!(output.status.code(), Some(11), "{}", stderr(&output));
    let printed: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(printed["outcome"], "declined");
    assert_eq!(printed["requests"][0]["state"], "declined");

    let request = fixture.request_release();
    let id = text(&request["request_id"]);
    let answered = value(fixture.run(&["ack", &id, "--session", &holder, "--json"]));
    assert_eq!(answered["request_id"], json!(request["request_id"]));
    assert_eq!(succeeded(wait(&[])), "src/owned.rs: released\n");
}

#[test]
fn release_reports_the_path_and_explain_lists_the_holders() {
    let fixture = Fixture::new();
    let holder = fixture.holder.to_string();
    assert_eq!(succeeded(fixture.run(&["explain"])), "No active leases.\n");
    fixture.claim(fixture.holder, "src/owned.rs");
    fixture.claim(fixture.holder, "b.rs");

    let report = value(fixture.run(&["explain", "src/owned.rs", "--json"]));
    assert_eq!(report["leases"].as_array().unwrap().len(), 1);
    let view = &report["leases"][0];
    let printed = succeeded(fixture.run(&["explain", "src/owned.rs"]));
    let row = format!(
        "session {:<4} {:<9} {:<8} src/owned.rs\n    basis: {}",
        holder,
        "explicit",
        text(&view["liveness"]),
        text(&view["liveness_evidence"]["basis"]),
    );
    assert!(printed.starts_with(&row), "{printed}");
    assert_eq!(printed.lines().count(), 2, "{printed}");

    assert_eq!(
        succeeded(fixture.run(&["release", "b.rs", "--session", &holder])),
        format!("Session {holder} released b.rs.\n")
    );
    assert_eq!(
        succeeded(fixture.run(&["release", "src/owned.rs", "--session", &holder, "--json"])),
        "{\"released\":\"src/owned.rs\"}\n"
    );
    assert_eq!(succeeded(fixture.run(&[])), "No active leases.\n");
}
