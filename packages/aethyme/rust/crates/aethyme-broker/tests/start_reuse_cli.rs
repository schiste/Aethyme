//! Checkout lifecycle phase 6: a plain `broker start` continues the caller's
//! one idle session for the same work, `--new` forces a new one, and the
//! churn counters reach `broker status --json`.

use std::path::Path;
use std::process::{Command, Output};

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
mod common;

const TASK: &str = "Fix the widget parser overflow bug";
const AGENT: &str = "Reuse Agent <reuse@example.invalid>";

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
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture() -> common::FixtureRepository {
    let tmp = common::FixtureRepository::new();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(tmp.path().join("README.md"), "fixture\n").unwrap();
    std::fs::write(tmp.path().join(".gitignore"), "/.aethyme/\n").unwrap();
    git(tmp.path(), &["add", "README.md", ".gitignore"]);
    git(tmp.path(), &["commit", "-qm", "init"]);
    tmp
}

fn run(repo: &Path, args: &[&str]) -> Output {
    // No agent holds these sessions: ownership comes from the identity
    // alone, whichever agent happens to run the test.
    common::broker_cli_for_fixture(CLI, args, repo)
        .current_dir(repo)
        .env("AETHYME_AGENT_PID", "none")
        .output()
        .unwrap()
}

fn json(output: &Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON ({error}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

fn start(repo: &Path, task: &str, agent: &str, extra: &[&str]) -> serde_json::Value {
    let mut args = vec!["start", "--task", task, "--agent", agent, "--json"];
    args.extend_from_slice(extra);
    json(&run(repo, &args))
}

/// Make a session wait: idle for four days, in its row and in the Git
/// metadata the broker reads its activity from.
fn make_idle(fixture: &common::FixtureRepository, session: &serde_json::Value) {
    let id = session["id"].as_i64().unwrap();
    let name = Path::new(session["worktree_path"].as_str().unwrap())
        .file_name()
        .unwrap()
        .to_owned();
    let meta = fixture.path().join(".git/worktrees").join(name);
    for file in ["index", "HEAD"] {
        let status = Command::new("touch")
            .args(["-t", "202001010000"])
            .arg(meta.join(file))
            .status()
            .unwrap();
        assert!(status.success());
    }
    let mut broker = common::open_fixture_repository_broker(fixture).unwrap();
    let database = broker.store().db_path().to_path_buf();
    drop(broker);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    rusqlite::Connection::open(database)
        .unwrap()
        .execute(
            "UPDATE sessions SET status = 'idle', last_activity_at = ?1 WHERE id = ?2",
            rusqlite::params![now - 4 * 86_400_000, id],
        )
        .unwrap();
}

#[test]
fn start_reuses_the_idle_session_and_new_forces_a_session() {
    let tmp = fixture();
    let first = start(tmp.path(), TASK, AGENT, &[]);
    let first_id = first["id"].as_i64().unwrap();
    assert!(first.get("start_reuse").is_none(), "nothing matched yet");

    // An active session is not waiting: a second start creates another.
    let active = start(tmp.path(), "Rework the exporter retry loop", AGENT, &[]);
    assert_ne!(active["id"].as_i64().unwrap(), first_id);

    make_idle(&tmp, &first);
    let reused = start(tmp.path(), "fix the WIDGET parser overflow bug", AGENT, &[]);
    assert_eq!(reused["id"].as_i64().unwrap(), first_id, "{reused}");
    assert_eq!(reused["outcome"], "reused");
    assert_eq!(reused["start_reuse"]["reused"], true);
    assert_eq!(reused["start_reuse"]["session_id"], first_id);
    assert_eq!(reused["start_reuse"]["owner"], "agent_identity");
    assert_eq!(reused["start_reuse"]["reason"], "same_task");
    assert!(
        reused["start_reuse"]["force_new"]
            .as_str()
            .unwrap()
            .contains("start --new")
    );

    // `--new` creates even though a matching session waits.
    make_idle(&tmp, &first);
    let forced = start(tmp.path(), TASK, AGENT, &["--new"]);
    assert_ne!(forced["id"].as_i64().unwrap(), first_id);
    assert_eq!(forced["start_reuse"]["reused"], false);
    assert_eq!(forced["start_reuse"]["forced_new"], true);
    assert_eq!(forced["start_reuse"]["duplicate_candidates"], 1);

    // Another agent's identity is never reused, and is no suggestion.
    make_idle(&tmp, &first);
    let other = start(tmp.path(), TASK, "Other Agent <other@example.invalid>", &[]);
    assert_ne!(other["id"].as_i64().unwrap(), first_id);
    assert_eq!(other["start_reuse"]["reused"], false);
    assert_eq!(other["start_reuse"]["suggestions"], serde_json::json!([]));

    let status = json(&run(tmp.path(), &["status", "--json"]));
    let counts = &status["session_churn"]["today"]["counts"];
    assert_eq!(counts["session_start_new"], 4, "{status}");
    assert_eq!(counts["session_start_reuse_hit"], 1);
    assert!(
        counts["session_start_duplicate_candidate"]
            .as_u64()
            .unwrap()
            >= 2
    );
    assert!(
        status["session_churn"]["today"]["prepare_count"]
            .as_u64()
            .unwrap()
            >= 4
    );
}
