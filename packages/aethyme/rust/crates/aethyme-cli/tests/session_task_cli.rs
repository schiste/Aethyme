//! Every session has a task, and its agent is told it again when it matters:
//! driven through the built router against a real broker fixture.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const ROUTER: &str = env!("CARGO_BIN_EXE_aethyme");

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("worktrees")).unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "init"]);
        let repo = repo.canonicalize().unwrap();
        Self { tmp, repo }
    }

    /// `agent` is the pid the broker takes as the calling agent; `None` is a
    /// person at a terminal. The test process stands in for an agent runtime.
    fn run(&self, cwd: &Path, agent: Option<u32>, args: &[&str], stdin: &str) -> Output {
        use std::io::Write;
        let mut child = Command::new(ROUTER)
            .args(args)
            .current_dir(cwd)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("AETHYME_WORKTREE_ROOT", self.tmp.path().join("worktrees"))
            .env("AETHYME_HOST_CACHE_DIR", self.tmp.path().join("cache"))
            .env("AETHYME_HOST_STATE_DIR", self.tmp.path().join("host-state"))
            .env("AETHYME_UPDATE_CHECK", "off")
            .env("AETHYME_CHAU7_MCP_BRIDGE", "/__aethyme_test_no_bridge__")
            .env("AETHYME_AGENT_PID", agent.unwrap_or(0).to_string())
            .env_remove("AETHYME_REPO")
            .env_remove("AETHYME_AGENT")
            .env_remove("AETHYME_BROKER_DB")
            .env_remove("AETHYME_SESSION_TAB_NAME")
            .env_remove("AETHYME_CHAU7_TAB_NAME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn json(&self, cwd: &Path, agent: Option<u32>, args: &[&str]) -> serde_json::Value {
        let output = self.run(cwd, agent, args, "");
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn start(&self, agent: Option<u32>, task: &str) -> (String, PathBuf) {
        let args = ["broker", "start", "--new", "--task", task, "--json"];
        let started = self.json(&self.repo, agent, &args);
        (
            started["id"].to_string(),
            PathBuf::from(started["worktree_path"].as_str().unwrap()),
        )
    }

    fn diff_base(&self, id: &str) -> String {
        let output = Command::new("/usr/bin/sqlite3")
            .arg(self.repo.join(".aethyme/broker.db"))
            .arg(format!("SELECT diff_base FROM sessions WHERE id = {id}"))
            .output()
            .unwrap();
        let base = String::from_utf8(output.stdout).unwrap().trim().to_owned();
        assert_eq!(base.len(), 40, "diff base: {base:?}");
        base
    }

    /// The context one hook event injects; empty when it stays silent.
    fn hook(&self, cwd: &Path, agent: Option<u32>, event: &str) -> String {
        let output = self.run(cwd, agent, &["hook", event], r#"{"source":"compact"}"#);
        assert!(output.status.success(), "{output:?}");
        if output.stdout.is_empty() {
            return String::new();
        }
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        value["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
}

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("/usr/bin/git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(repo)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn a_session_cannot_be_created_without_a_task() {
    let fixture = Fixture::new();
    let worktree = fixture.tmp.path().join("own");
    git(
        &fixture.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "own",
            worktree.to_str().unwrap(),
        ],
    );
    for args in [
        &["broker", "start", "--adopt"][..],
        &["broker", "start", "--reuse"],
        &["broker", "start", "--replace-stale"],
        &["broker", "start", "--adopt", "--task", "  "],
        &["broker", "start", "--task", ""],
    ] {
        let output = fixture.run(&worktree, None, args, "");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?} was accepted");
        assert!(stderr.contains("--task"), "{args:?}: {stderr}");
    }
    let args = ["broker", "start", "--adopt", "--task", "first", "--json"];
    let adopted = fixture.json(&worktree, None, &args);
    assert_eq!(adopted["task"], "first");
    let reused = fixture.json(&worktree, None, &["broker", "start", "--reuse", "--json"]);
    assert_eq!(reused["task"], "first", "a plain reuse keeps its task");
}

#[test]
fn an_update_keeps_the_baseline_and_the_original_until_a_follow_up() {
    let fixture = Fixture::new();
    let (id, worktree) = fixture.start(None, "first goal");
    let base = fixture.diff_base(&id);
    let before = fixture.json(&worktree, None, &["broker", "task", "--json"]);
    assert_eq!(before["task"], "first goal");
    assert!(before["original_task"].is_null());

    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "work"]);
    for task in ["second goal", "third goal"] {
        let args = ["broker", "task", "--session", &id, "--set", task, "--json"];
        let updated = fixture.json(&fixture.repo, None, &args);
        assert_eq!(updated["task"], task);
        assert_eq!(updated["original_task"], "first goal");
        assert_eq!(updated["changed"], true);
    }
    let status = fixture.json(&worktree, None, &["broker", "status", "--json"]);
    assert_eq!(status["session"]["task"], "third goal");
    assert_eq!(fixture.diff_base(&id), base, "the baseline moved");

    let follow_up = ["broker", "start", "--reuse", "--task", "next", "--json"];
    fixture.json(&worktree, None, &follow_up);
    let after = fixture.json(&worktree, None, &["broker", "task", "--json"]);
    assert_eq!(after["task"], "next");
    assert!(after["original_task"].is_null(), "{after}");
}

#[test]
fn the_task_returns_on_events_and_not_in_between() {
    let fixture = Fixture::new();
    let agent = Some(std::process::id());
    let (id, worktree) = fixture.start(agent, "first goal");
    let told = |text: &str| text.contains(&format!("Session {id} task"));

    let started = fixture.hook(&worktree, agent, "SessionStart");
    assert!(
        started.contains(&format!("Session {id} task: first goal")),
        "{started}"
    );
    assert!(
        started.contains(&format!("broker task --session {id} --set")),
        "{started}"
    );
    assert!(
        told(&fixture.hook(&worktree, agent, "SessionStart")),
        "every compaction"
    );
    for event in ["UserPromptSubmit", "PostToolUse", "UserPromptSubmit"] {
        let text = fixture.hook(&worktree, agent, event);
        assert!(!told(&text), "{event} repeated the task: {text}");
    }

    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "work"]);
    assert!(!told(&fixture.hook(&worktree, agent, "PostToolUse")));
    let prompt = fixture.hook(&worktree, agent, "UserPromptSubmit");
    assert!(
        prompt.contains("if this prompt changes the goal"),
        "{prompt}"
    );
    assert!(!told(&fixture.hook(&worktree, agent, "UserPromptSubmit")));

    // The agent's own update is not echoed; the user's is, once.
    let set = |agent, task| {
        let args = ["broker", "task", "--session", &id, "--set", task, "--json"];
        fixture.json(&worktree, agent, &args);
    };
    set(agent, "second goal");
    assert!(!told(&fixture.hook(&worktree, agent, "PostToolUse")));
    set(None, "third goal");
    let changed = fixture.hook(&worktree, agent, "PostToolUse");
    assert!(changed.contains("task is now: third goal"), "{changed}");
    assert!(changed.contains("Original task: first goal"), "{changed}");
    assert!(!told(&fixture.hook(&worktree, agent, "PostToolUse")));
}

#[test]
fn an_agent_in_the_main_checkout_is_told_the_session_it_holds() {
    let fixture = Fixture::new();
    let agent = Some(std::process::id());
    let (id, worktree) = fixture.start(agent, "held goal");

    let text = fixture.hook(&fixture.repo, agent, "SessionStart");
    assert!(
        text.contains(&format!("Session {id} task: held goal")),
        "{text}"
    );
    assert!(
        text.contains(&format!("cd '{}'", worktree.display())),
        "{text}"
    );
    assert!(!text.contains("has no broker session"), "{text}");
    assert_eq!(fixture.hook(&fixture.repo, agent, "UserPromptSubmit"), "");
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "work"]);
    let prompt = fixture.hook(&fixture.repo, agent, "UserPromptSubmit");
    assert!(prompt.contains("held goal"), "{prompt}");

    let other = fixture.hook(&fixture.repo, None, "SessionStart");
    assert!(other.contains("has no broker session"), "{other}");
    assert!(!other.contains("held goal"), "{other}");
}
