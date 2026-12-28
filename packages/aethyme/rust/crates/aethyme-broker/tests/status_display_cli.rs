//! The text `broker status` prints for recorded state.
//!
//! Sessions, leases and release requests are made with the CLI; the other
//! records are written straight into the fixture's broker database, so each
//! section of the full view has a known content.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rusqlite::Connection;
use serde_json::Value;

mod common;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

struct Fixture {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
}

impl Fixture {
    /// A repository with two sessions.
    fn new() -> Self {
        let tmp = common::canonical_tempdir();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "init"]);
        let fixture = Self { _tmp: tmp, repo };
        for task in ["holder", "requester"] {
            fixture.ok(&["start", "--task", task, "--json"]);
        }
        fixture
    }

    fn run(&self, args: &[&str]) -> Output {
        common::broker_cli_for_fixture(CLI, args, &self.repo)
            .current_dir(&self.repo)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(args)).unwrap()
    }

    fn database(&self) -> Connection {
        Connection::open(self.repo.join(".aethyme/broker.db")).unwrap()
    }

    /// Session 1 holds `count` paths and session 2 asks for each.
    fn release_requests(&self, count: usize) {
        for n in 0..count {
            let path = format!("src/p{n:02}.rs");
            self.ok(&["advanced", "leases", "claim", &path, "--session", "1"]);
            self.ok(&[
                "advanced",
                "leases",
                "request-release",
                &path,
                "--session",
                "2",
                "--reason",
                "needed",
            ]);
        }
    }
}

/// The lines from the first one starting with `first` to the next blank one.
fn section(text: &str, first: &str) -> Vec<String> {
    let mut lines = text.lines().skip_while(|line| !line.starts_with(first));
    let section: Vec<String> = lines
        .by_ref()
        .take_while(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    assert!(!section.is_empty(), "no `{first}` in:\n{text}");
    section
}

/// Digit runs as `#`, for lines carrying clock readings.
fn undigit(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let mut out = String::new();
            for c in line.chars() {
                if !c.is_ascii_digit() {
                    out.push(c);
                } else if !out.ends_with('#') {
                    out.push('#');
                }
            }
            out
        })
        .collect()
}

fn context_label(agent: &Value) -> String {
    let parts: Vec<&str> = ["repository_name", "tab_name", "ai_provider"]
        .iter()
        .filter_map(|name| agent[*name].as_str())
        .collect();
    if parts.is_empty() {
        "-".to_string()
    } else {
        parts.join(" / ")
    }
}

/// Eleven or twelve of everything a status list caps at ten.
fn seed(fixture: &Fixture) {
    let database = fixture.database();
    for n in 1..=11 {
        database
            .execute(
                "INSERT INTO advisories (identity, session_id, severity, paths_json,
                     evidence_json, created_at)
                 VALUES (?1, 1, 'warning', '[]', '[]', 1)",
                [format!("adv-{n}")],
            )
            .unwrap();
    }
    database
        .execute(
            "INSERT INTO advisory_delivery_metrics (advisory_id, session_id, surface,
                 first_shown_at, last_shown_at, show_count, acted_at, action)
             VALUES (1, 1, 'inventory', 1, 2, 3, 2, 'acknowledged')",
            [],
        )
        .unwrap();
    // Queue entries 1 to 11 are promoted and exposed, 12 rejected, 13 current.
    for n in 1..=13 {
        let status = match n {
            12 => "rejected",
            13 => "submitted",
            _ => "promoted",
        };
        database
            .execute(
                "INSERT INTO merge_queue (id, session_id, head_commit, base_commit, status,
                     created_at, updated_at)
                 VALUES (?1, 1, ?2, ?2, ?3, 1, 1)",
                rusqlite::params![n, format!("{n:040}"), status],
            )
            .unwrap();
    }
    for n in 1..=11 {
        let paths = if n == 1 { r#"["a"]"# } else { r#"["a","b"]"# };
        database
            .execute(
                "INSERT INTO entry_path_exposures (queue_entry_id, promotion_sha, paths_json,
                     created_at)
                 VALUES (?1, ?2, ?3, 1)",
                rusqlite::params![n, format!("{n:040}"), paths],
            )
            .unwrap();
    }
    // Operation 1 holds its repository's lock, 2 is behind it, 3 to 11 are
    // alone on theirs.
    for n in 1..=11 {
        let (repository, status) = match n {
            1 => ("acme/one", "running"),
            2 => ("acme/one", "prepared"),
            3 => ("acme/two", "outcome_unknown"),
            _ => ("acme/three", "prepared"),
        };
        database
            .execute(
                "INSERT INTO coordinated_operations (session_id, provider, repository, scope,
                     effect, status, command_json, pid, created_at, updated_at)
                 VALUES (1, 'github', ?1, 'pr/1', 'write', ?2, '[]', ?3, 1, 1)",
                rusqlite::params![repository, status, std::process::id()],
            )
            .unwrap();
    }
    database
        .execute(
            "INSERT OR REPLACE INTO meta (key, value)
                 VALUES ('collaboration_fence', 'capture is required')",
            [],
        )
        .unwrap();
}

fn submit_record(fixture: &Fixture, session: i64, pid: u32, phase: &str, progress_at_ms: i64) {
    let directory = fixture.repo.join(".aethyme/run/submits");
    std::fs::create_dir_all(&directory).unwrap();
    let record = serde_json::json!({
        "session_id": session, "pid": pid, "started_at_ms": session, "phase": phase,
        "phase_started_at_ms": session, "last_progress_at_ms": progress_at_ms,
        "last_progress": if session == 1 { "gate fmt" } else { "" },
    });
    std::fs::write(
        directory.join(format!("session-{session}.json")),
        record.to_string(),
    )
    .unwrap();
}

#[test]
fn the_full_view_lists_every_recorded_section_and_caps_each_at_ten() {
    let fixture = Fixture::new();
    fixture.release_requests(11);
    seed(&fixture);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    submit_record(
        &fixture,
        1,
        std::process::id(),
        "verifying the merged tree",
        1,
    );
    submit_record(
        &fixture,
        2,
        999_999_999,
        "waiting for a verification slot",
        now,
    );

    let status = fixture.json(&["status", "--full", "--json"]);
    let text = fixture.ok(&["status", "--full"]);
    let head = git(&fixture.repo, &["rev-parse", "HEAD"]);

    assert_eq!(
        text.lines().next().unwrap(),
        format!(
            "Integration: {} @ {}",
            status["integration_branch"].as_str().unwrap(),
            &status["integration_head"].as_str().unwrap()[..12]
        )
    );
    assert!(
        text.lines()
            .nth(1)
            .unwrap()
            .ends_with(&format!(" @ {}", &head[..12])),
        "{text}"
    );

    let requests = status["lease_release_requests"].as_array().unwrap();
    assert_eq!(requests.len(), 11);
    let mut expected = vec![
        "Lease release requests: # pending (optional heads-ups: nobody waits for a reply and no lease blocks edits)"
            .to_string(),
    ];
    for request in requests.iter().take(10) {
        expected.push(format!(
            "  request {}: session {} asked session {} to release {} (",
            request["request_id"],
            request["requester_session_id"],
            request["holder_session_id"],
            request["path"].as_str().unwrap()
        ));
    }
    let listed = section(&text, "Lease release requests:");
    assert_eq!(listed.len(), 12, "{listed:?}");
    assert_eq!(undigit(&listed[..1]), expected[..1]);
    for (line, prefix) in listed[1..11].iter().zip(&expected[1..]) {
        assert!(line.starts_with(prefix.as_str()), "{line} / {prefix}");
        assert!(line.ends_with(" ago)"), "{line}");
    }
    assert_eq!(listed[11], "  and 1 more pending release requests");

    let mut expected = vec!["Outstanding advisories: 11".to_string()];
    for id in (2..=11).rev() {
        expected.push(format!("  {id} [warning]: \"adv-{id}\""));
        expected.push(format!(
            "    inspect: aethyme broker advanced advisories show {id}"
        ));
        expected.push(format!(
            "    acknowledge: aethyme broker advanced advisories ack {id}"
        ));
    }
    expected.push("  and 1 more; inspect: aethyme broker advanced advisories list".into());
    assert_eq!(section(&text, "Outstanding advisories:"), expected);

    let floor = status["collaboration_fence"]["min_compatible_schema"]
        .as_i64()
        .unwrap();
    assert_eq!(
        section(&text, "Collaboration fence:"),
        [format!(
            "Collaboration fence: broker.db requires schema {floor} or newer (capture is required); binaries older than that cannot open this repository, and this does not lift if required capture is turned off"
        )]
    );

    let mut expected = vec![
        "Publication exposures: 11 promoted entries not yet verified on remote main".to_string(),
    ];
    for n in 1..=10 {
        let paths = if n == 1 { "1 path" } else { "2 paths" };
        expected.push(format!("  qid {n} @ 000000000000: {paths}"));
    }
    expected.push("  and 1 more".into());
    expected.push("  inspect: aethyme broker advanced exposures plan".into());
    assert_eq!(section(&text, "Publication exposures:"), expected);

    let operations = section(&text, "Coordinated operations:");
    assert_eq!(
        operations[0],
        "Coordinated operations: 11 unresolved, 1 holding a write lock, 9 waiting"
    );
    assert_eq!(operations.len(), 13, "{operations:?}");
    for (line, id, repository, state, role) in [
        (&operations[1], 1, "acme/one", "running", "holding"),
        (&operations[2], 2, "acme/one", "prepared", "blocked by 1"),
        (&operations[3], 3, "acme/two", "outcome_unknown", "queued"),
    ] {
        let prefix = format!(
            "  op {id:<6} sess {:<4} {:<7} lock {repository:<28} {state:<9} ",
            1, "github"
        );
        assert!(line.starts_with(&prefix), "{line}");
        assert!(line.contains(&format!("  {role} :: ")), "{line}");
    }
    assert_eq!(operations[11], "  and 1 more");
    assert_eq!(
        operations[12],
        "  inspect: aethyme broker advanced operations list"
    );

    let mut expected = vec![format!(
        "{:<4} {:<8} {:<8} {:<30} {:<24} TASK",
        "ID", "STATUS", "ORIGIN", "REPO / TAB / PROVIDER", "BRANCH"
    )];
    for agent in status["agents"].as_array().unwrap() {
        expected.push(format!(
            "{:<4} {:<8} {:<8} {:<30} {:<24} {}",
            agent["id"].as_i64().unwrap_or_default(),
            agent["derived_status"].as_str().unwrap(),
            agent["origin"].as_str().unwrap_or_default(),
            context_label(agent),
            agent["branch"].as_str().unwrap_or_default(),
            agent["task"].as_str().unwrap_or_default(),
        ));
    }
    assert_eq!(section(&text, "ID "), expected);

    let leases = section(&text, "Planned explicit leases:");
    let mut expected = vec!["Planned explicit leases:".to_string()];
    for lease in status["leases"].as_array().unwrap() {
        if lease["kind"] == "explicit" {
            expected.push(format!(
                "  session {}: {}",
                lease["session_id"],
                lease["path"].as_str().unwrap()
            ));
        }
    }
    assert_eq!(leases, expected);

    assert_eq!(
        section(&text, "Current merge queue:"),
        [
            "Current merge queue:".to_string(),
            "QID  SID  QSTATUS     HEAD".to_string(),
            format!("{:<4} {:<4} {:<11} 000000000000", 13, 1, "submitted"),
        ]
    );

    assert_eq!(
        undigit(&section(&text, "Submits in progress:")),
        [
            "Submits in progress:",
            "  session #: verifying the merged tree for #m#s (total #m#s, last progress #m#s ago) -- possibly stalled",
            "    last: gate fmt",
            "  session #: waiting for a verification slot for #m#s (total #m#s, last progress #s ago) -- process gone",
        ]
    );

    assert_eq!(
        section(&text, "Queue history:"),
        [
            "Queue history: 12 terminal entries (promoted 11, rejected 1).",
            "  inspect: aethyme broker advanced queue history",
        ]
    );
    assert_eq!(
        section(&text, "Advisory delivery:"),
        [
            "Advisory delivery: 11 shown, 1 actioned, 25 displays.",
            "  inspect: aethyme broker advanced advisories metrics",
        ]
    );
}

/// A repository with a tracked upstream and a checkout on another branch.
#[test]
fn a_refresh_names_the_checkout_and_its_upstream() {
    let fixture = Fixture::new();
    let remote = fixture.repo.parent().unwrap().join("remote.git");
    git(
        &fixture.repo,
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    git(
        &fixture.repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&fixture.repo, &["push", "-q", "-u", "origin", "main"]);
    git(&fixture.repo, &["remote", "set-head", "origin", "main"]);
    git(&fixture.repo, &["switch", "-q", "-c", "topic"]);
    git(&fixture.repo, &["commit", "-qm", "topic", "--allow-empty"]);
    git(&fixture.repo, &["branch", "-q", "-u", "origin/main"]);
    let head = git(&fixture.repo, &["rev-parse", "HEAD"]);
    let base = git(&fixture.repo, &["rev-parse", "main"]);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let pid = std::process::id();
    submit_record(&fixture, 1, pid, "verifying the merged tree", now);
    submit_record(&fixture, 2, pid, "waiting for a verification slot", now);

    let text = fixture.ok(&["status", "--refresh"]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[1],
        format!("Baseline:    refs/remotes/origin/main @ {}", &base[..12]),
        "{text}"
    );
    assert_eq!(lines[2], format!("Checkout:    {}", &head[..12]), "{text}");
    assert_eq!(
        lines[3],
        format!(
            "Upstream:    origin/main @ {} (local main ahead by 1 commit)",
            &base[..12]
        ),
        "{text}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("    position 1 of 1 waiting")),
        "{text}"
    );
}

#[test]
fn a_recorded_artifact_sweep_is_summarised_or_reported_unreadable() {
    let fixture = Fixture::new();
    fixture.ok(&["status", "--full"]);
    let database = fixture.database();
    let key: String = database
        .query_row(
            "SELECT key FROM meta WHERE key LIKE 'gc.artifact_sweep.v2.%.last_report'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    // No further sweep may replace the report under test.
    std::fs::write(
        fixture.repo.join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    let store = |value: &str| {
        database
            .execute(
                "UPDATE meta SET value = ?2 WHERE key = ?1",
                [key.as_str(), value],
            )
            .unwrap();
    };
    let example = |path: Value| serde_json::json!({"reason": "busy", "path": path});
    let report = serde_json::json!({
        "at_ms": 5, "scope": "repository", "complete": false,
        "directories_reclaimed": 2, "entries_reclaimed": 7,
        "observed_logical_file_bytes": 2048, "bytes_accounting_complete": false,
        "preparation_cache_bytes_reclaimed": 0,
        "blockers": {"total": 9, "by_reason": {"busy": 8, "open": 1}, "omitted_examples": 5,
            "examples": [example("a".into()), example(Value::Null), example("c".into()),
                example("d".into())]},
    });
    store(&report.to_string());
    let text = fixture.ok(&["status", "--full"]);
    assert_eq!(
        section(&text, "Artifact cache sweep:")[..],
        [
            "Artifact cache sweep: repository at 5 (incomplete), 2 directories, 7 entries, 2.0 KiB logical file bytes observed during traversal for later-unlinked entries",
            "  artifact-sweep byte accounting is incomplete",
            "  artifact-sweep blockers: 9 (busy=8, open=1); 5 examples omitted",
            "    busy: a",
            "    busy",
            "    busy: c",
        ]
    );
    store("not json");
    let text = fixture.ok(&["status", "--full"]);
    let line = &section(&text, "Artifact cache sweep report unavailable:")[0];
    assert!(
        line.contains("scoped artifact-sweep report is invalid JSON"),
        "{line}"
    );
}

#[test]
fn the_session_view_text_lists_its_pending_release_requests_and_stack() {
    let fixture = Fixture::new();
    fixture.release_requests(11);
    fixture.ok(&["start", "--task", "child", "--stack-on", "1", "--json"]);
    let view = fixture.json(&["status", "--session", "1", "--json"]);
    let text = fixture.ok(&["status", "--session", "1"]);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("Aethyme session 1 ("), "{text}");
    let scratch = lines
        .iter()
        .find(|line| line.starts_with("Scratch directory: "));
    assert!(scratch.is_some(), "{text}");
    let at = lines
        .iter()
        .position(|line| line.starts_with("Coordination: "))
        .unwrap();
    assert_eq!(
        lines[at],
        "Coordination: 11 pending lease release request(s) involving this session (optional heads-ups; no reply needed)."
    );
    let records = view["lease_release_requests"]["records"]
        .as_array()
        .unwrap();
    assert_eq!(records.len(), 10);
    assert_eq!(view["lease_release_requests"]["omitted_count"], 1);
    for (line, record) in lines[at + 1..].iter().zip(records) {
        assert_eq!(
            *line,
            format!(
                "  request {} for {} (session {} → session {})",
                record["request_id"],
                record["path"],
                record["requester_session_id"],
                record["holder_session_id"]
            )
        );
    }
    assert_eq!(
        lines.last().unwrap(),
        &"Details: aethyme broker status --full --json"
    );

    fixture
        .database()
        .execute("UPDATE session_stacks SET parent_state = 'closed'", [])
        .unwrap();
    let view = fixture.json(&["status", "--session", "3", "--json"]);
    let action = view["stack"]["next_action"].as_str().unwrap();
    let text = fixture.ok(&["status", "--session", "3"]);
    assert!(
        text.lines().any(|line| line == format!("Stack: {action}")),
        "{text}"
    );
}

#[test]
fn compact_and_summary_text_name_the_stacks_and_the_summary() {
    let fixture = Fixture::new();
    fixture.ok(&["start", "--task", "child", "--stack-on", "1", "--json"]);
    let stacks = fixture.json(&["status", "--json"])["session_stacks"].clone();
    let text = fixture.ok(&["status"]);
    let line = format!(
        "Stacks: {} stacked session(s), {} needing attention.",
        stacks["count"], stacks["needs_attention"]
    );
    assert!(text.lines().any(|found| found == line), "{text}");

    let summary = fixture.json(&["status", "--summary", "--json"]);
    let text = fixture.ok(&["status", "--summary"]);
    assert_eq!(
        text.lines().next().unwrap(),
        summary["summary"]["message"].as_str().unwrap()
    );
}

#[test]
fn conflicting_status_flags_are_refused_in_a_fixed_order() {
    let fixture = Fixture::new();
    let error = |args: &[&str]| {
        let output = fixture.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    };
    let compact = " For compact status run `aethyme broker status --json`.";
    let full = " For the whole repository run `aethyme broker status --full --json`.";
    let session = " For this session run `aethyme broker status --session 1 --json`.";
    for (args, conflict, hint) in [
        (
            &["status", "--session-view", "--full"][..],
            "--session-view requires --session <id> and --json, and cannot be combined with --full, --summary or --refresh.",
            full,
        ),
        (
            &["status", "--full", "--compact", "--summary"],
            "--full cannot be combined with --compact, --summary, --session or --since-revision.",
            full,
        ),
        (
            &["status", "--since-revision", "t", "--summary"],
            "--since-revision requires JSON compact status and cannot be combined with --summary or --refresh.",
            compact,
        ),
        (
            &["status", "--session", "1", "--refresh", "--summary"],
            "--session cannot be combined with --summary or --refresh.",
            session,
        ),
        (
            &["status", "--refresh", "--summary", "--compact"],
            "--refresh and --summary cannot be combined.",
            compact,
        ),
        (
            &["status", "--compact", "--summary"],
            "--compact and --summary cannot be combined.",
            compact,
        ),
        (
            &["status", "--compact", "--refresh"],
            "--compact and --refresh cannot be combined.",
            compact,
        ),
    ] {
        let message = error(args);
        assert!(
            message.contains(&format!("{conflict}{hint}")),
            "{args:?}: {message}"
        );
    }
}
