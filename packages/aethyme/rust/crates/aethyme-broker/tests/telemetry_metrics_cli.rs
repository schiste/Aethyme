//! End-to-end audit ledger persistence and broker metrics CLI contract.

mod common;
#[path = "telemetry_metrics_cli/window.rs"]
mod window;

use std::path::Path;
use std::process::{Command, Output};

use aethyme_broker::audit::{BrokerEvent, BrokerOutcome, BrokerStage, NewBrokerEvent};
use common::{FixtureRepository, open_fixture_repository_broker};

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");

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
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn fixture() -> FixtureRepository {
    let fixture = FixtureRepository::new();
    let repo = fixture.path();
    git(repo, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
    std::fs::write(
        repo.join(".aethyme/config.toml"),
        "[vcs]\nbackend = \"git\"\n[metrics]\nstarvation_rebase_count = 1\nstarvation_age_hours = 1\n",
    )
    .unwrap();
    std::fs::write(repo.join("README.md"), "fixture\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", "init"]);
    fixture
}

fn add_worktree(fixture: &FixtureRepository, branch: &str, name: &str) -> std::path::PathBuf {
    let worktree = fixture.owner_path().join(name);
    git(
        fixture.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            branch,
            worktree.to_str().unwrap(),
            "HEAD",
        ],
    );
    worktree
}

#[allow(clippy::too_many_arguments)]
fn record(
    broker: &mut aethyme_broker::Broker,
    root: &Path,
    stage: BrokerStage,
    outcome: BrokerOutcome,
    session_id: i64,
    trace_id: &str,
    train_id: Option<&str>,
    duration_ms: i64,
    files: &[&str],
    metadata: serde_json::Value,
) -> BrokerEvent {
    let mut event = NewBrokerEvent::new(stage, outcome, duration_ms);
    event.session_id = Some(session_id);
    event.trace_id = Some(trace_id.to_owned());
    event.train_id = train_id.map(str::to_owned);
    event.base_target_sha = Some("base-sha".into());
    event.head_commit_sha = Some("head-sha".into());
    event.files_touched_count = i64::try_from(files.len()).unwrap();
    event.conflicted_files = files.iter().map(|path| (*path).to_owned()).collect();
    event.metadata = metadata;
    broker
        .store()
        .record_broker_event(root, event)
        .expect("record broker telemetry event")
}

fn run_metrics(broker: &aethyme_broker::Broker, repo: &Path) -> Output {
    let mut command = common::broker_cli(CLI, &["metrics", "--window", "24h", "--format", "json"]);
    command.current_dir(repo);
    broker
        .configure_storage_context_for_child(&mut command)
        .expect("bind metrics CLI to fixture storage context");
    command.output().unwrap()
}

#[test]
fn event_stages_mirror_to_sqlite_and_jsonl_and_metrics_cli_aggregates_them() {
    let fixture = fixture();
    let second_worktree = add_worktree(&fixture, "agent/metrics-two", "metrics-two");
    let third_worktree = add_worktree(&fixture, "agent/metrics-starved", "metrics-starved");
    let mut broker = open_fixture_repository_broker(&fixture).unwrap();
    let first = broker
        .adopt(fixture.path(), Some("metrics first session"))
        .unwrap();
    let second = broker
        .adopt(&second_worktree, Some("metrics second session"))
        .unwrap();
    let starved = broker
        .adopt(&third_worktree, Some("metrics starved session"))
        .unwrap();
    let database = rusqlite::Connection::open(fixture.path().join(".aethyme/broker.db"))
        .expect("open fixture broker database");
    let old_created_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        - 2 * 3_600_000;
    for session_id in [second.id, starved.id] {
        database
            .execute(
                "UPDATE sessions SET created_at = ?1 WHERE id = ?2",
                rusqlite::params![old_created_at, session_id],
            )
            .unwrap();
    }
    let train_id = "train-metrics-cli";

    let mut recorded = Vec::new();
    recorded.push(record(
        &mut broker,
        fixture.path(),
        BrokerStage::WorkspaceCreate,
        BrokerOutcome::Ok,
        first.id,
        "trace-first",
        None,
        3,
        &[],
        serde_json::json!({}),
    ));
    recorded.push(record(
        &mut broker,
        fixture.path(),
        BrokerStage::AgentExec,
        BrokerOutcome::Ok,
        first.id,
        "trace-first",
        None,
        7,
        &[],
        serde_json::json!({"pid": 101, "aethyme_version": "caller-supplied"}),
    ));
    for session in [first.id, second.id] {
        recorded.push(record(
            &mut broker,
            fixture.path(),
            BrokerStage::RebaseSync,
            BrokerOutcome::Ok,
            session,
            if session == first.id {
                "trace-first"
            } else {
                "trace-second"
            },
            None,
            if session == first.id { 40 } else { 60 },
            &[],
            serde_json::json!({"rebased": true}),
        ));
    }
    recorded.push(record(
        &mut broker,
        fixture.path(),
        BrokerStage::RebaseSync,
        BrokerOutcome::Ok,
        starved.id,
        "trace-starved",
        None,
        99,
        &[],
        serde_json::json!({"rebased": false}),
    ));
    recorded.push(record(
        &mut broker,
        fixture.path(),
        BrokerStage::ConflictDetected,
        BrokerOutcome::Conflict,
        first.id,
        "trace-first",
        None,
        11,
        &["src/lib.rs"],
        serde_json::json!({"rebase_count": 1}),
    ));
    recorded.push(record(
        &mut broker,
        fixture.path(),
        BrokerStage::ConflictResolved,
        BrokerOutcome::Ok,
        first.id,
        "trace-first",
        None,
        45,
        &["src/lib.rs"],
        serde_json::json!({}),
    ));
    for (index, duration_ms) in [10, 20, 30].into_iter().enumerate() {
        recorded.push(record(
            &mut broker,
            fixture.path(),
            BrokerStage::GateRun,
            BrokerOutcome::Ok,
            first.id,
            "trace-first",
            Some(train_id),
            duration_ms,
            &[],
            serde_json::json!({"gate": format!("gate-{index}")}),
        ));
    }
    recorded.push(record(
        &mut broker,
        fixture.path(),
        BrokerStage::TrainAssemble,
        BrokerOutcome::Ok,
        first.id,
        "trace-first",
        Some(train_id),
        5,
        &[],
        serde_json::json!({"batch_size": 2}),
    ));
    recorded.push(record(
        &mut broker,
        fixture.path(),
        BrokerStage::TrainBisect,
        BrokerOutcome::Bisected,
        first.id,
        "trace-first",
        Some(train_id),
        8,
        &["src/failing.rs"],
        serde_json::json!({"reason": "jj_conflict"}),
    ));
    for (session_id, trace_id) in [(first.id, "trace-first"), (second.id, "trace-second")] {
        recorded.push(record(
            &mut broker,
            fixture.path(),
            BrokerStage::PrPush,
            BrokerOutcome::Ok,
            session_id,
            trace_id,
            Some(train_id),
            9,
            &[],
            serde_json::json!({"pr_number": 12}),
        ));
    }
    recorded.push(record(
        &mut broker,
        fixture.path(),
        BrokerStage::PrPush,
        BrokerOutcome::Error,
        starved.id,
        "trace-starved",
        Some("train-failed-publication"),
        15,
        &[],
        serde_json::json!({"failure_phase": "publication"}),
    ));

    let database_count: i64 = database
        .query_row("SELECT COUNT(*) FROM broker_events", [], |row| row.get(0))
        .unwrap();
    assert!(database_count >= i64::try_from(recorded.len()).unwrap());
    for event in &recorded {
        let row: (String, String, i64, String, String) = database
            .query_row(
                "SELECT trace_id, stage, duration_ms, conflicted_files_json, metadata_json
                 FROM broker_events WHERE event_id = ?1",
                [event.event_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0, event.trace_id);
        assert_eq!(row.1, event.stage.as_str());
        assert_eq!(row.2, event.duration_ms);
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&row.3).unwrap(),
            event.conflicted_files_json
        );
        let metadata: serde_json::Value = serde_json::from_str(&row.4).unwrap();
        assert_eq!(metadata["aethyme_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(metadata, event.metadata_json);
        if event.stage == BrokerStage::AgentExec {
            assert_eq!(metadata["pid"], 101);
        }
    }

    let jsonl = std::fs::read_to_string(fixture.path().join(".aethyme/telemetry/events.jsonl"))
        .expect("read JSONL event mirror");
    let mirrored = jsonl
        .lines()
        .map(|line| serde_json::from_str::<BrokerEvent>(line).unwrap())
        .collect::<Vec<_>>();
    for event in &recorded {
        let mirror = mirrored
            .iter()
            .find(|mirror| mirror.event_id == event.event_id)
            .expect("every SQLite event is present in JSONL");
        assert_eq!(mirror.trace_id, event.trace_id);
        assert_eq!(mirror.duration_ms, event.duration_ms);
        assert_eq!(mirror.conflicted_files_json, event.conflicted_files_json);
        assert_eq!(mirror.metadata_json, event.metadata_json);
    }

    let output = run_metrics(&broker, fixture.path());
    assert!(
        output.status.success(),
        "metrics CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let metrics = &report["optimization"];
    assert_eq!(metrics["throughput"]["sessions_completed"], 2);
    assert_eq!(metrics["throughput"]["consolidated_prs_pushed"], 1);
    assert_eq!(metrics["throughput"]["compression_ratio"], 2.0);
    assert_eq!(
        metrics["latency_ms"]["session_lead_time"]["sample_count"],
        2
    );
    assert_eq!(metrics["latency_ms"]["gate_execution"]["p50"], 20);
    assert_eq!(metrics["latency_ms"]["gate_execution"]["p95"], 30);
    assert_eq!(metrics["latency_ms"]["gate_execution"]["p99"], 30);
    assert_eq!(metrics["latency_ms"]["rebase_sync"]["p50"], 60);
    assert_eq!(metrics["latency_ms"]["conflict_resolution"]["p50"], 45);
    assert_eq!(
        metrics["conflicts"]["rebase_count_by_session"][first.id.to_string()],
        1
    );
    assert_eq!(
        metrics["conflicts"]["rebase_count_by_session"][starved.id.to_string()],
        0
    );
    assert_eq!(metrics["conflicts"]["conflict_rate_pct"], 100.0 / 3.0);
    assert_eq!(
        metrics["conflicts"]["conflict_hotspots"][0]["path"],
        "src/failing.rs"
    );
    assert_eq!(metrics["conflicts"]["train_bisections"], 1);
    assert_eq!(metrics["starvation"]["count"], 3);
    let starved_ids = metrics["starvation"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|session| session["session_id"].as_i64())
        .collect::<Vec<_>>();
    assert!(starved_ids.contains(&second.id));
    assert!(starved_ids.contains(&starved.id));
    assert!(starved_ids.contains(&first.id));
}
