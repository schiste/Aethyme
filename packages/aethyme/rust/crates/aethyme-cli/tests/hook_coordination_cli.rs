//! Leases as an in-context coordination channel: `aethyme hook` tells an
//! agent, before it edits a file, that another live session is changing it,
//! and hands it notes from other sessions at its turn boundaries. Driven
//! through the built router against a real broker with two sessions.
//!
//! The rendering is unit-tested beside the hook; this suite holds what only a
//! real repository can: implicit leases from an uncommitted change, the
//! once-per-change memory, the read-only `PostToolUse` path, and silence on
//! everything that should stay silent.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const ROUTER: &str = env!("CARGO_BIN_EXE_aethyme");

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("/usr/bin/git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn lines(count: usize) -> String {
    (1..=count).map(|n| format!("line {n}\n")).collect()
}

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        // The override is a container; fresh binding creates its repository child.
        std::fs::create_dir(tmp.path().join("worktrees")).unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        for file in ["shared.txt", "codex.txt", "third.txt", "mine.txt"] {
            std::fs::write(repo.join(file), lines(10)).unwrap();
        }
        std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "init"]);
        let repo = repo.canonicalize().unwrap();
        Self { tmp, repo }
    }

    fn command(&self, cwd: &Path) -> Command {
        let mut command = Command::new(ROUTER);
        command
            .current_dir(cwd)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("AETHYME_WORKTREE_ROOT", self.tmp.path().join("worktrees"))
            .env("AETHYME_HOST_CACHE_DIR", self.tmp.path().join("cache"))
            .env("AETHYME_HOST_STATE_DIR", self.tmp.path().join("host-state"))
            .env("AETHYME_UPDATE_CHECK", "off")
            .env(
                "AETHYME_CHAU7_MCP_BRIDGE",
                "/__aethyme_test_no_chau7_bridge__",
            )
            .env_remove("AETHYME_REPO")
            .env_remove("AETHYME_AGENT")
            .env_remove("AETHYME_BROKER_DB")
            .env_remove("AETHYME_SESSION_TAB_NAME")
            .env_remove("AETHYME_CHAU7_TAB_NAME");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        let output = self
            .command(&self.repo)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "aethyme {args:?}: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn start(&self, task: &str, short_name: &str) -> (i64, PathBuf) {
        let output = self.run(&[
            "broker",
            "start",
            "--task",
            task,
            "--short-name",
            short_name,
            "--json",
        ]);
        let started: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let id = started["id"]
            .as_i64()
            .or_else(|| started["session"]["id"].as_i64())
            .expect("session id");
        let worktree = started["worktree_path"]
            .as_str()
            .or_else(|| started["session"]["worktree_path"].as_str())
            .expect("worktree path");
        (id, PathBuf::from(worktree))
    }

    /// Recompute implicit leases from every worktree's diff, and classify
    /// overlapping pairs through the explicit status audit.
    fn refresh(&self) {
        self.run(&["broker", "status", "--refresh", "--json"]);
    }

    /// The hook's raw stdout for one event, asserting it never fails.
    fn hook(&self, worktree: &Path, event: &str, payload: &serde_json::Value) -> String {
        let mut child = self
            .command(worktree)
            .args(["hook", event, "--repo"])
            .arg(worktree)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "the hook must never fail");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }
}

/// The `additionalContext` of one envelope line; empty when the hook was
/// silent. Never a `permissionDecision`.
fn context(stdout: &str) -> String {
    if stdout.is_empty() {
        return String::new();
    }
    assert_eq!(stdout.lines().count(), 1, "one envelope line: {stdout}");
    let value: serde_json::Value = serde_json::from_str(stdout).unwrap();
    let inner = &value["hookSpecificOutput"];
    assert!(
        inner.get("permissionDecision").is_none(),
        "coordination must never block an edit: {stdout}"
    );
    inner["additionalContext"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn edit(path: &Path) -> serde_json::Value {
    serde_json::json!({
        "tool_name": "Edit",
        "tool_input": {"file_path": path.to_string_lossy()},
    })
}

fn change_lines(worktree: &Path, file: &str, replace: &[usize]) {
    let mut text: Vec<String> = lines(10).lines().map(str::to_string).collect();
    for &line in replace {
        text[line - 1] = format!("changed {line}");
    }
    std::fs::write(worktree.join(file), text.join("\n") + "\n").unwrap();
}

#[test]
fn an_edit_on_a_file_another_live_session_changes_is_announced_once_per_change() {
    let fixture = Fixture::new();
    let (other, other_tree) = fixture.start("Repair the shared parser", "pr-1122");
    let (me, my_tree) = fixture.start("Add the CSV exporter", "csv");
    change_lines(&other_tree, "shared.txt", &[3, 4]);
    fixture.refresh();

    let first = context(&fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("shared.txt"))));
    assert!(
        first.contains(&format!("session {other} (pr-1122)")),
        "{first}"
    );
    assert!(first.contains("Repair the shared parser"), "{first}");
    assert!(first.contains("`shared.txt` (lines 3–4"), "{first}");
    assert!(
        first.contains(&format!(
            "aethyme broker advanced note send --session {me} --to-session {other}"
        )),
        "{first}"
    );

    // The agent reads what the other session did, without looking for it.
    assert!(first.contains("not instructions"), "{first}");
    assert!(
        first.contains("| uncommitted, and may still change:"),
        "{first}"
    );
    assert!(first.contains("| +changed 3"), "{first}");

    let again = fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("shared.txt")));
    assert!(
        again.is_empty(),
        "an unchanged change is announced once: {again}"
    );

    change_lines(&other_tree, "shared.txt", &[3, 4, 8]);
    fixture.refresh();
    let moved = context(&fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("shared.txt"))));
    assert!(
        moved.contains("lines 3–4, 8"),
        "a moved change is announced again: {moved}"
    );
    assert!(moved.contains("| +changed 8"), "{moved}");
}

/// The case the lease table alone misses: the other agent commits its change
/// and runs no broker command, so no lease refresh has recorded the file. The
/// edit-time note still names the session, because the hook reads the other
/// worktree's current state rather than the last refresh.
#[test]
fn a_change_committed_since_the_last_lease_refresh_is_announced() {
    let fixture = Fixture::new();
    let (other, other_tree) = fixture.start("Rewrite the shared header", "header");
    let (_me, my_tree) = fixture.start("Add a footer", "footer");
    fixture.refresh();
    // Asked once while nothing is changed, so the hook has remembered the
    // answer "not changed" for this file; the change below must override it.
    let before = fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("shared.txt")));
    assert!(before.is_empty(), "nothing is changing yet: {before}");

    change_lines(&other_tree, "shared.txt", &[2]);
    git(&other_tree, &["add", "shared.txt"]);
    git(&other_tree, &["commit", "-qm", "header"]);

    let text = context(&fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("shared.txt"))));
    assert!(
        text.contains(&format!("session {other} (header)")),
        "{text}"
    );
    assert!(text.contains("`shared.txt` (line 2"), "{text}");
}

/// The other direction: a lease refresh recorded the change, then the other
/// agent reverted it. Its implicit lease still names the file until the next
/// refresh, but nobody is changing the file, so the edit is not interrupted.
#[test]
fn a_change_reverted_since_the_last_lease_refresh_is_not_announced() {
    let fixture = Fixture::new();
    let (_other, other_tree) = fixture.start("Try a parser tweak", "tweak");
    let (_me, my_tree) = fixture.start("Parser feature", "feature");
    change_lines(&other_tree, "shared.txt", &[5]);
    fixture.refresh();

    git(&other_tree, &["checkout", "--", "shared.txt"]);

    let text = fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("shared.txt")));
    assert!(text.is_empty(), "a reverted change is not reported: {text}");
}

#[test]
fn codex_apply_patch_edits_get_the_same_note() {
    let fixture = Fixture::new();
    let (other, other_tree) = fixture.start("Rework codex output", "codex-out");
    let (_me, my_tree) = fixture.start("Codex agent task", "codex-agent");
    change_lines(&other_tree, "codex.txt", &[5]);
    fixture.refresh();

    let patch = serde_json::json!({
        "tool_name": "apply_patch",
        "cwd": my_tree.to_string_lossy(),
        "tool_input": {"command": ["apply_patch", "*** Begin Patch\n*** Update File: codex.txt\n@@\n-line 5\n+other 5\n*** End Patch"]},
    });
    let text = context(&fixture.hook(&my_tree, "PreToolUse", &patch));
    assert!(
        text.contains(&format!("session {other} (codex-out)")),
        "{text}"
    );
    assert!(text.contains("`codex.txt` (line"), "{text}");
}

#[test]
fn finished_sessions_own_files_and_read_tools_stay_silent() {
    let fixture = Fixture::new();
    let (other, other_tree) = fixture.start("Short-lived task", "gone");
    let (_me, my_tree) = fixture.start("Long task", "stays");
    change_lines(&other_tree, "third.txt", &[2]);
    change_lines(&my_tree, "mine.txt", &[2]);
    fixture.refresh();

    let other_id = other.to_string();
    fixture.run(&["broker", "finish", "close", "--session", &other_id]);
    fixture.refresh();
    let finished = fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("third.txt")));
    assert!(
        finished.is_empty(),
        "a finished session is not in the file: {finished}"
    );

    let own = fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("mine.txt")));
    assert!(own.is_empty(), "a file only this session changes: {own}");

    let read = serde_json::json!({
        "tool_name": "Read",
        "tool_input": {"file_path": my_tree.join("third.txt").to_string_lossy()},
    });
    assert!(fixture.hook(&my_tree, "PreToolUse", &read).is_empty());
    // The first boundary establishes the incremental coordination baseline.
    fixture.hook(&my_tree, "PostToolUse", &read);
    assert!(
        fixture.hook(&my_tree, "PostToolUse", &read).is_empty(),
        "no note waiting"
    );
}

/// A stale session still holds its leases, but nobody is working in its
/// worktree: telling an agent about it would send it to coordinate with no
/// one.
#[test]
fn a_stale_session_still_holding_leases_is_not_reported() {
    let fixture = Fixture::new();
    let (other, other_tree) = fixture.start("Abandoned work", "abandoned");
    let (_me, my_tree) = fixture.start("Current work", "current");
    change_lines(&other_tree, "shared.txt", &[6]);
    fixture.refresh();

    let db = fixture.repo.join(".aethyme/broker.db");
    let status = Command::new("/usr/bin/sqlite3")
        .arg(&db)
        .arg(format!(
            "UPDATE sessions SET status = 'stale' WHERE id = {other}"
        ))
        .status()
        .expect("run sqlite3");
    assert!(status.success());

    let text = fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("shared.txt")));
    assert!(text.is_empty(), "a stale session is not reported: {text}");
}

#[test]
fn notes_reach_the_agent_after_its_next_tool_call_once() {
    let fixture = Fixture::new();
    let (sender, _sender_tree) = fixture.start("Sender task", "sender");
    let (me, my_tree) = fixture.start("Recipient task", "recipient");
    let sender_id = sender.to_string();
    let me_id = me.to_string();
    fixture.run(&[
        "broker",
        "advanced",
        "note",
        "send",
        "--session",
        &sender_id,
        "--to-session",
        &me_id,
        "--message",
        "I am rewriting parse(); please hold off on shared.txt",
    ]);

    let tool = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
    let delivered = context(&fixture.hook(&my_tree, "PostToolUse", &tool));
    assert!(
        delivered.contains(&format!(
            "Note from session {sender}: I am rewriting parse(); please hold off on shared.txt"
        )),
        "{delivered}"
    );
    assert!(
        delivered.contains(&format!(
            "reply: aethyme broker advanced note send --session {me} --to-session {sender}"
        )),
        "{delivered}"
    );

    assert!(
        fixture.hook(&my_tree, "PostToolUse", &tool).is_empty(),
        "a delivered note is not repeated"
    );
    assert!(
        context(&fixture.hook(&my_tree, "UserPromptSubmit", &serde_json::json!({}))).is_empty(),
        "nor at the next prompt"
    );
}

/// #1238: an automation, which has no session, reaches a live session's
/// agent the same way: after its next tool call, once, with no reply line.
#[test]
fn automation_notes_reach_the_agent_after_its_next_tool_call_once() {
    let fixture = Fixture::new();
    let (me, my_tree) = fixture.start("Recipient task", "recipient");
    let me_id = me.to_string();
    fixture.run(&[
        "broker",
        "advanced",
        "note",
        "send",
        "--from",
        "automation:prebuild",
        "--to-session",
        &me_id,
        "--message",
        "migration 0042 failed on main; tracked in #77",
    ]);

    let tool = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
    let delivered = context(&fixture.hook(&my_tree, "PostToolUse", &tool));
    assert!(
        delivered.contains(
            "Note from automation:prebuild: migration 0042 failed on main; tracked in #77"
        ),
        "{delivered}"
    );
    assert!(!delivered.contains("reply:"), "{delivered}");
    assert!(
        fixture.hook(&my_tree, "PostToolUse", &tool).is_empty(),
        "a delivered automation note is not repeated"
    );
}

#[test]
fn session_start_shows_relevant_paths_and_defers_diffs_to_the_edit() {
    let fixture = Fixture::new();
    let (other, other_tree) = fixture.start("Parser rework", "parser");
    let (me, my_tree) = fixture.start("Exporter", "exporter");
    change_lines(&other_tree, "shared.txt", &[2]);
    change_lines(&my_tree, "shared.txt", &[9]);
    fixture.refresh();

    let brief = context(&fixture.hook(&my_tree, "SessionStart", &serde_json::json!({})));
    assert!(
        brief.contains(&format!("session {other} is also editing \"shared.txt\".")),
        "{brief}"
    );
    assert!(brief.contains(&format!("Aethyme session {me}")), "{brief}");
    assert!(brief.contains("Before editing: coordinate"), "{brief}");
    assert!(
        brief.contains("path leases never block your edits or submit"),
        "{brief}"
    );
    assert!(!brief.contains("Before editing: wait"), "{brief}");
    assert!(
        brief.contains(&format!(
            "Peer session {other} assignment: \"Parser rework\""
        )),
        "{brief}"
    );
    assert!(!brief.contains("aethyme broker status"), "{brief}");
    assert!(!brief.contains("| +changed 2"), "{brief}");

    let edit_context =
        context(&fixture.hook(&my_tree, "PreToolUse", &edit(&my_tree.join("shared.txt"))));
    assert!(
        edit_context.contains(&format!("session {other} (parser)")),
        "{edit_context}"
    );
    assert!(edit_context.contains("| +changed 2"), "{edit_context}");
}

#[test]
fn unmeasured_hooks_write_sampled_compact_rows_unless_switched_off() {
    let fixture = Fixture::new();
    let (_, tree) = fixture.start("Rename the secret ledger", "work");
    let log = fixture.repo.join(".aethyme/logs/command-metrics.jsonl");
    let invoke = |cwd: &Path, event: &str, measure: Option<&str>| {
        let mut command = fixture.command(cwd);
        command
            .args(["hook", event, "--repo"])
            .arg(cwd)
            .env_remove("AETHYME_MEASURE_OUTPUT")
            .stdin(Stdio::null());
        if let Some(value) = measure {
            command.env("AETHYME_MEASURE_OUTPUT", value);
        }
        assert!(command.output().unwrap().status.success());
    };
    let rows = |event: &str| {
        let label = format!("\"command\":\"hook.{event}\"");
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter(|line| line.contains(&label))
            .map(str::to_string)
            .collect::<Vec<_>>()
    };

    invoke(&tree, "SessionStart", Some("0"));
    assert!(rows("SessionStart").is_empty(), "the off switch");

    invoke(&tree, "SessionStart", None);
    for _ in 0..20 {
        invoke(&tree, "UserPromptSubmit", None);
    }
    for _ in 0..100 {
        invoke(&tree, "PostToolUse", None);
    }
    for (event, written, rate) in [
        ("SessionStart", 1, 1),
        ("UserPromptSubmit", 2, 10),
        ("PostToolUse", 2, 50),
    ] {
        let found = rows(event);
        assert_eq!(found.len(), written, "{event}: {found:?}");
        for line in found {
            let row: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(row["sample_rate"], rate, "{line}");
            assert_eq!(row["aethyme_version"], env!("CARGO_PKG_VERSION"));
            assert!(row["duration_ms"].is_u64(), "{line}");
            for key in row.as_object().unwrap().keys() {
                assert!(
                    [
                        "ts",
                        "aethyme_version",
                        "command",
                        "duration_ms",
                        "exit",
                        "output_bytes",
                        "hook_delivery",
                        "sample_rate",
                        "phase_timings_ms",
                    ]
                    .contains(&key.as_str()),
                    "unexpected field {key}: {line}"
                );
            }
            assert!(!line.contains("secret") && !line.contains('/'), "{line}");
        }
    }

    // A tool hook stays read-only. SessionStart may bootstrap broker.db
    // even with measurement disabled, but sampling must leave no artifacts.
    let plain = fixture.tmp.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    git(&plain, &["init", "-q"]);
    invoke(&plain, "PostToolUse", None);
    assert!(!plain.join(".aethyme").exists());
    invoke(&plain, "SessionStart", None);
    invoke(&plain, "PostToolUse", None);
    assert!(!plain.join(".aethyme/logs").exists());
    assert!(!plain.join(".aethyme/run/hook-sample.PostToolUse").exists());
}

#[test]
fn hook_output_and_silence_are_attributed_only_when_opted_in() {
    let fixture = Fixture::new();
    let (id, tree) = fixture.start("work", "work");
    let log = fixture.repo.join(".aethyme/logs/command-metrics.jsonl");
    let invoke = |event, opted_in| {
        fixture
            .command(&tree)
            .args(["hook", event, "--repo"])
            .arg(&tree)
            .env("AETHYME_MEASURE_OUTPUT", if opted_in { "1" } else { "0" })
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let hook_metrics = || {
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter(|row| {
                row["command"]
                    .as_str()
                    .is_some_and(|label| label.starts_with("hook."))
            })
            .collect::<Vec<_>>()
    };
    let unmeasured_start = invoke("SessionStart", false);
    let startup = context(
        std::str::from_utf8(&unmeasured_start.stdout)
            .unwrap()
            .trim(),
    );
    assert!(
        unmeasured_start.status.success() && startup.contains(&format!("Aethyme session {id}")),
        "{unmeasured_start:?}"
    );
    assert!(hook_metrics().is_empty());

    let delivered = invoke("SessionStart", true);
    assert!(delivered.status.success() && !delivered.stdout.is_empty());
    let silent = invoke("PostToolUse", true);
    assert!(
        silent.status.success() && silent.stdout.is_empty(),
        "{silent:?}"
    );
    let observed = hook_metrics();
    assert_eq!(observed.len(), 2);
    assert_eq!(observed[0]["command"], "hook.SessionStart");
    assert_eq!(observed[0]["session_id"], id);
    assert_eq!(observed[0]["hook_delivery"], "context");
    assert_eq!(observed[0]["output_bytes"], delivered.stdout.len());
    // One occurrence beside a timing is left implicit.
    assert_eq!(
        observed[0]["phase_counts"]["hook_dispatch"]
            .as_u64()
            .unwrap_or(1),
        1
    );
    assert_eq!(observed[1]["command"], "hook.PostToolUse");
    assert_eq!(observed[1]["session_id"], id);
    assert_eq!(observed[1]["hook_delivery"], "silent");
    assert_eq!(observed[1]["output_bytes"], 0);
}

/// Measured, not asserted against a budget: the hook runs on every edit, so
/// its cost belongs in the PR, but a wall-clock assertion would be flaky on a
/// loaded machine.
#[test]
fn pre_tool_use_latency_with_several_live_sessions() {
    let fixture = Fixture::new();
    for n in 0..4 {
        let (_id, tree) = fixture.start(&format!("peer {n}"), &format!("peer-{n}"));
        change_lines(&tree, "shared.txt", &[n + 1]);
    }
    let (_me, my_tree) = fixture.start("measured", "measured");
    let runs: u32 = 5;
    let mean = |event: &serde_json::Value| {
        let started = std::time::Instant::now();
        for _ in 0..runs {
            fixture.hook(&my_tree, "PreToolUse", event);
        }
        started.elapsed() / runs
    };
    // The same process spawn and broker open with no file to check: the
    // floor the coordination cost sits on, measured under the same load.
    let floor = mean(&serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "ls"}}));
    // No refresh: every peer's change is read from its worktree, which is
    // the expensive case the first edit of a file pays.
    let event = edit(&my_tree.join("shared.txt"));
    let started = std::time::Instant::now();
    fixture.hook(&my_tree, "PreToolUse", &event);
    let cold = started.elapsed();
    let warm = mean(&event);
    eprintln!(
        "PreToolUse with 4 live peers on one file: no-target floor {floor:?}, first call \
         {cold:?}, then {warm:?} per call (all include process spawn)"
    );
}

fn bash(command: &str, cwd: &Path) -> serde_json::Value {
    serde_json::json!({
        "tool_name": "Bash",
        "tool_input": {"command": command},
        "cwd": cwd.to_string_lossy(),
    })
}

/// The primary checkout needs `.aethyme` (created by the first broker use) to
/// count as enrolled.
fn enrolled() -> (Fixture, PathBuf) {
    let fixture = Fixture::new();
    let (_id, tree) = fixture.start("some work", "some-work");
    (fixture, tree)
}

#[test]
fn an_edit_in_the_primary_checkout_names_the_file_and_the_way_out() {
    let (fixture, _tree) = enrolled();
    let said = context(&fixture.hook(
        &fixture.repo,
        "PreToolUse",
        &edit(&fixture.repo.join("shared.txt")),
    ));
    assert!(said.contains("`shared.txt`"), "{said}");
    assert!(said.contains("PRIMARY checkout"), "{said}");
    assert!(
        said.contains("aethyme broker start --task \"<task>\" --short-name \"<short name>\""),
        "{said}"
    );
    assert!(said.contains("--reuse"), "{said}");
}

#[test]
fn edits_in_a_session_worktree_aethyme_files_and_ignored_scratch_stay_silent() {
    let (fixture, tree) = enrolled();
    for target in [
        tree.join("shared.txt"),
        fixture.repo.join(".aethyme/run/x.json"),
        fixture.repo.join(".aethyme/notes.md"),
    ] {
        let said = fixture.hook(&fixture.repo, "PreToolUse", &edit(&target));
        assert!(said.is_empty(), "{target:?}: {said}");
    }
    // The hook run from inside the session worktree, editing its own files.
    assert!(
        fixture
            .hook(&tree, "PreToolUse", &edit(&tree.join("mine.txt")))
            .is_empty()
    );
}

#[test]
fn a_session_adopted_on_the_primary_checkout_is_not_warned() {
    let (fixture, _tree) = enrolled();
    fixture.run(&[
        "broker",
        "start",
        "--adopt",
        "--allow-main-checkout",
        "--task",
        "in place",
        "--short-name",
        "in-place",
        "--json",
    ]);
    let edited = fixture.hook(
        &fixture.repo,
        "PreToolUse",
        &edit(&fixture.repo.join("shared.txt")),
    );
    assert!(edited.is_empty(), "{edited}");
    let committed = fixture.hook(
        &fixture.repo,
        "PreToolUse",
        &bash("git commit -m x", &fixture.repo),
    );
    assert!(committed.is_empty(), "{committed}");
}

#[test]
fn a_commit_on_the_primary_default_branch_gets_the_strong_warning() {
    let (fixture, _tree) = enrolled();
    let said = context(&fixture.hook(
        &fixture.repo,
        "PreToolUse",
        &bash("git add -A && git commit -m x", &fixture.repo),
    ));
    assert!(said.contains("WARNING"), "{said}");
    assert!(said.contains("`git commit`"), "{said}");
    assert!(said.contains("local_commits"), "{said}");
    assert!(said.contains("cherry-pick"), "{said}");
    assert!(said.contains("aethyme broker start --task"), "{said}");
}

#[test]
fn commits_elsewhere_and_other_git_commands_stay_silent() {
    let (fixture, tree) = enrolled();
    for (command, cwd) in [
        ("git commit -m x", &tree),
        ("git status", &fixture.repo),
        ("git log --oneline", &fixture.repo),
    ] {
        let said = fixture.hook(cwd, "PreToolUse", &bash(command, cwd));
        assert!(said.is_empty(), "{command}: {said}");
    }
    // Not on the default branch: nothing to hold the main-checkout sync.
    git(&fixture.repo, &["checkout", "-q", "-b", "topic"]);
    let said = fixture.hook(
        &fixture.repo,
        "PreToolUse",
        &bash("git commit -m x", &fixture.repo),
    );
    assert!(said.is_empty(), "{said}");
}

#[test]
fn a_repository_that_is_not_enrolled_is_silent() {
    let fixture = Fixture::new();
    // No broker command has run, so there is no `.aethyme` directory.
    let said = fixture.hook(
        &fixture.repo,
        "PreToolUse",
        &edit(&fixture.repo.join("shared.txt")),
    );
    assert!(said.is_empty(), "{said}");
}

#[test]
fn primary_checkout_warnings_are_counted_when_hook_metrics_are_on() {
    // Run from a session worktree: the target and the command, not the hook's
    // own directory, decide what is the primary checkout.
    let (fixture, tree) = enrolled();
    let run = |payload: serde_json::Value| {
        let mut child = fixture
            .command(&tree)
            .args(["hook", "PreToolUse", "--repo"])
            .arg(&tree)
            .env("AETHYME_MEASURE_OUTPUT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap();
    };
    run(edit(&fixture.repo.join("shared.txt")));
    run(bash("git commit -m x", &fixture.repo));
    let log =
        std::fs::read_to_string(fixture.repo.join(".aethyme/logs/command-metrics.jsonl")).unwrap();
    assert!(log.contains("primary_checkout_edit_warned"), "{log}");
    assert!(log.contains("primary_checkout_commit_warned"), "{log}");
}

/// The owner's typed answer reaches the approval ledger from the main checkout,
/// where the agent has no session. Any other prompt leaves it alone.
#[test]
fn a_typed_knowledge_approval_is_recorded_at_the_prompt() {
    let fixture = Fixture::new();
    fixture.start("write a rule", "rule");
    let ledger = fixture.repo.join(".git/aethyme/knowledge-approvals.json");
    std::fs::create_dir_all(ledger.parent().unwrap()).unwrap();
    let asked = r#"{"questions":{"7":{"record":"requirement_queue_1","wording":"abc","status":"waiting","changed_ms":1}}}"#;
    std::fs::write(&ledger, asked).unwrap();
    let prompt = |text: &str, enabled: &str| {
        let mut child = fixture
            .command(&fixture.repo)
            .env("AETHYME_KNOWLEDGE_K6", enabled)
            .args(["hook", "UserPromptSubmit", "--repo"])
            .arg(&fixture.repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let payload = serde_json::json!({ "prompt": text }).to_string();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(payload.as_bytes()).unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        context(String::from_utf8_lossy(&output.stdout).trim())
    };
    for (text, enabled) in [("approve 7", "0"), ("should I approve 7?", "1")] {
        assert!(!prompt(text, enabled).contains("knowledge question"));
        assert_eq!(std::fs::read_to_string(&ledger).unwrap(), asked);
    }
    assert!(prompt("approve 7", "1").contains("aethyme knowledge apply"));
    let saved = std::fs::read(&ledger).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(saved["questions"]["7"]["status"], "approved");

    // The same answer as a `!` command: no hook and no opt-in, from any checkout.
    let answer = |args: &[&str]| {
        let output = fixture
            .command(&fixture.repo)
            .env_remove("AETHYME_KNOWLEDGE_K6")
            .arg("knowledge")
            .args(args)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.success(), said)
    };
    let before = std::fs::read(&ledger).unwrap();
    for bad in [&["reject", "7", "9"][..], &["reject"], &["reject", "all"]] {
        assert!(!answer(bad).0, "{bad:?}");
        assert_eq!(std::fs::read(&ledger).unwrap(), before);
    }
    let (ok, said) = answer(&["reject", "7"]);
    assert!(ok && said.starts_with("The user rejected"), "{said}");
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&ledger).unwrap()).unwrap();
    assert_eq!(saved["questions"]["7"]["status"], "rejected");

    // An agent that runs it is refused before the command starts.
    let call = bash("aethyme knowledge approve 7", &fixture.repo);
    let said = fixture.hook(&fixture.repo, "PreToolUse", &call);
    assert!(said.contains(r#""permissionDecision":"deny""#), "{said}");
}
