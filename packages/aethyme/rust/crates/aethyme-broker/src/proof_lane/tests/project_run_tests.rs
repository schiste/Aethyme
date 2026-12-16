use super::project_fixtures::{Fixture, write};
use super::{NOON_MS, commit, git, row};
use crate::proof_lane::config_lane::ProjectBudget;
use crate::proof_lane::ledger::{self, ProofOutcome};
use crate::proof_lane::project_admission::{ProjectUsage, admit, usage};
use crate::proof_lane::project_lock::{LANE_LOCK, try_lock};
use crate::proof_lane::{
    ProjectAction, ProjectLane, ProjectState, list_projects, run_project, stats_for_lane,
};

const FLIGHT: ProjectLane = ProjectLane::Flight;
const CERT: ProjectLane = ProjectLane::Cert;
const DAY: i64 = 86_400_000;

fn lane_row(lane: &str, outcome: ProofOutcome, tokens: u64, ts_ms: i64) -> ledger::LedgerRow {
    let mut row = row(&format!("{lane}:parser"), "head", outcome, ts_ms);
    row.lane = lane.into();
    row.project = Some("parser".into());
    row.tokens = ledger::TokenUsage {
        input: tokens,
        output: 0,
    };
    row
}

#[test]
fn resume_is_refused_while_a_decision_is_open() {
    let fixture = Fixture::new();
    fixture.mode(FLIGHT, "stop");
    let started = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    assert_eq!(started.status, "completed", "{:?}", started.error);
    assert_eq!(started.state_before, Some(ProjectState::New));
    assert_eq!(started.state_after, Some(ProjectState::AwaitingDecision));
    assert_eq!(fixture.invocations(FLIGHT), 1);

    let refused = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(refused.status, "awaiting_decision");
    assert_eq!(refused.open_decisions.len(), 1);
    assert_eq!(refused.open_decisions[0].id, "D1");
    assert_eq!(refused.open_decisions[0].question, "May lookup be empty?");
    assert!(refused.row.is_none());
    assert_eq!(fixture.invocations(FLIGHT), 1, "the adapter must not run");
    assert_eq!(
        ledger::load_all(&fixture.root).0.len(),
        1,
        "no row for a refusal"
    );

    // The human rules; only then does the project resume, and it finishes.
    let state = fixture.state(FLIGHT);
    write(
        &state.join("DECISIONS.md"),
        "## D1 [ruled] May lookup be empty?\n",
    );
    fixture.mode(FLIGHT, "report");
    let resumed = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(resumed.status, "completed", "{:?}", resumed.error);
    assert_eq!(resumed.state_after, Some(ProjectState::Reported));
    assert_eq!(fixture.invocations(FLIGHT), 2);
    let row = resumed.row.unwrap();
    assert_eq!(
        (row.outcome, row.lane.as_str()),
        (ProofOutcome::Proved, "flight")
    );
    assert_eq!(row.project.as_deref(), Some("parser"));
}

#[test]
fn start_and_resume_must_match_the_state() {
    let fixture = Fixture::new();
    let resume = fixture.request(FLIGHT, ProjectAction::Resume);
    let start = fixture.request(FLIGHT, ProjectAction::Start);
    assert_eq!(run_project(&fixture.config, &resume).status, "not_started");
    assert_eq!(fixture.invocations(FLIGHT), 0);
    fixture.mode(FLIGHT, "unavailable");
    let first = run_project(&fixture.config, &start);
    assert_eq!(first.row.unwrap().outcome, ProofOutcome::AdapterUnavailable);
    assert_eq!(first.state_after, Some(ProjectState::Unavailable));
    // An unavailable project may start again (the adapter retries its preflight).
    fixture.mode(FLIGHT, "plain");
    let second = run_project(&fixture.config, &start);
    assert_eq!(second.status, "completed", "{:?}", second.error);
    assert_eq!(second.state_after, Some(ProjectState::Idle));
    assert_eq!(
        run_project(&fixture.config, &start).status,
        "already_started"
    );
    assert_eq!(run_project(&fixture.config, &resume).status, "completed");
    let mut unknown = fixture.request(FLIGHT, ProjectAction::Start);
    unknown.name = "nope".into();
    assert_eq!(
        run_project(&fixture.config, &unknown).status,
        "unknown_project"
    );
}

#[test]
fn a_held_project_or_lane_is_refused_without_running() {
    let fixture = Fixture::new();
    let start = fixture.request(FLIGHT, ProjectAction::Start);
    let project = try_lock(&fixture.root, FLIGHT, "parser").unwrap().unwrap();
    let report = run_project(&fixture.config, &start);
    assert_eq!(report.status, "already_running");
    assert_eq!(report.state_before, Some(ProjectState::Running));
    drop(project);
    let lane = try_lock(&fixture.root, FLIGHT, LANE_LOCK).unwrap().unwrap();
    assert_eq!(run_project(&fixture.config, &start).status, "lane_busy");
    drop(lane);
    assert_eq!(fixture.invocations(FLIGHT), 0);
}

#[test]
fn the_budget_is_counted_per_lane_per_day_and_per_week() {
    let budget = ProjectBudget {
        max_sessions_per_day: 2,
        max_tokens_per_session: 2_000_000,
        max_tokens_per_week: 5_000_000,
        ..ProjectBudget::default()
    };
    let now = NOON_MS;
    let rows = vec![
        lane_row("flight", ProofOutcome::Unknown, 1_000_000, now - 1_000),
        lane_row("flight", ProofOutcome::Proved, 500_000, now - 2 * DAY),
        // Another lane's sessions and a breeze row never count against flight.
        lane_row("cert", ProofOutcome::Proved, 9_000_000, now - 1_000),
        lane_row("breeze", ProofOutcome::Proved, 9_000_000, now - 1_000),
        // Older than a week, and a decline to start: neither counts.
        lane_row("flight", ProofOutcome::Proved, 9_000_000, now - 8 * DAY),
        lane_row("flight", ProofOutcome::AdapterUnavailable, 0, now - 500),
    ];
    let spent = usage(&rows, "flight", now);
    assert_eq!(
        spent,
        ProjectUsage {
            sessions_today: 1,
            tokens_today: 1_000_000,
            tokens_week: 1_500_000,
        }
    );
    assert_eq!(usage(&rows, "cert", now).tokens_week, 9_000_000);
    assert_eq!(admit(&spent, &budget), Ok(()));
    let two = ProjectUsage {
        sessions_today: 2,
        ..spent
    };
    assert_eq!(admit(&two, &budget), Err("max_sessions_per_day"));
    let heavy = ProjectUsage {
        tokens_week: 3_000_001,
        ..spent
    };
    assert_eq!(admit(&heavy, &budget), Err("max_tokens_per_week"));
    let exact = ProjectUsage {
        tokens_week: 3_000_000,
        ..spent
    };
    assert_eq!(admit(&exact, &budget), Ok(()));
}

#[test]
fn a_session_the_budget_refuses_does_not_start() {
    let mut fixture = Fixture::new();
    fixture.config.flight.budget.max_sessions_per_day = 1;
    fixture.config.flight.budget.max_tokens_per_session = 1_000;
    fixture.config.flight.budget.max_tokens_per_week = 5_000;
    // Today's breeze and cert rows do not count against flight.
    let now = crate::clock::epoch_ms();
    ledger::append(
        &fixture.root,
        &[
            lane_row("breeze", ProofOutcome::Proved, 100_000, now),
            lane_row("cert", ProofOutcome::Proved, 100_000, now),
        ],
    )
    .unwrap();
    let start = fixture.request(FLIGHT, ProjectAction::Start);
    assert_eq!(run_project(&fixture.config, &start).status, "completed");
    let resume = fixture.request(FLIGHT, ProjectAction::Resume);
    let refused = run_project(&fixture.config, &resume);
    assert_eq!(
        (refused.status, refused.budget_refused),
        ("budget_refused", Some("max_sessions_per_day"))
    );
    assert_eq!(refused.usage.unwrap().sessions_today, 1);
    assert_eq!(fixture.invocations(FLIGHT), 1);
    // More sessions a day, but this week's tokens leave no room.
    fixture.config.flight.budget.max_sessions_per_day = 5;
    fixture.mode(FLIGHT, "tokens=4500");
    assert_eq!(run_project(&fixture.config, &resume).status, "completed");
    let weekly = run_project(&fixture.config, &resume);
    assert_eq!(weekly.budget_refused, Some("max_tokens_per_week"));
    assert_eq!(fixture.invocations(FLIGHT), 2);
    // The cert lane has its own budget and is untouched.
    assert_eq!(
        run_project(
            &fixture.config,
            &fixture.request(CERT, ProjectAction::Resume)
        )
        .status,
        "completed"
    );
}

#[test]
fn a_change_to_the_owner_only_files_between_sessions_is_reported() {
    let fixture = Fixture::new();
    let state = fixture.state(FLIGHT);
    write(&state.join("Props/p.txt"), "property one\n");
    write(&state.join("pinned/Pinned/Challenge.lean"), "theorem a\n");
    let first = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    assert!(!first.pinned_changed, "the first session has no baseline");
    let digest = first.row.unwrap().pinned_digest.unwrap();
    assert_eq!(digest.len(), 64);

    let resume = fixture.request(FLIGHT, ProjectAction::Resume);
    let steady = run_project(&fixture.config, &resume);
    assert!(!steady.pinned_changed);
    assert_eq!(steady.row.unwrap().pinned_digest.unwrap(), digest);

    // The owner changes one statement and pins another.
    write(&state.join("Props/p.txt"), "property one, reworded\n");
    write(&state.join("pinned/Pinned/More.lean"), "theorem b\n");
    let changed = run_project(&fixture.config, &resume);
    assert!(changed.pinned_changed);
    assert_eq!(
        changed.pinned_changed_paths,
        [
            ".code-proof/flight/Props/p.txt",
            ".code-proof/flight/pinned/Pinned/More.lean"
        ]
    );
    assert!(changed.pinned_modified_during_session.is_empty());
    let row = changed.row.unwrap();
    assert!(row.pinned_changed);
    assert_ne!(row.pinned_digest.unwrap(), digest);
    // Reported once: the changed state is the next baseline.
    assert!(!run_project(&fixture.config, &resume).pinned_changed);
}

#[test]
fn owner_only_files_written_during_a_session_are_a_breach() {
    let fixture = Fixture::new();
    fixture.mode(FLIGHT, "tamper");
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    assert_eq!(
        report.pinned_modified_during_session,
        [".code-proof/flight/Props/agent.txt"]
    );
    assert!(report.pinned_changed);
    let row = report.row.unwrap();
    assert!(row.reason.unwrap().contains("changed during the session"));
}

#[test]
fn a_proved_session_that_wrote_owner_only_files_is_an_error_and_counts_nothing() {
    let fixture = Fixture::new();
    fixture.mode(FLIGHT, "report-tamper");
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    assert_eq!(
        report.pinned_modified_during_session,
        [".code-proof/flight/pinned/x"]
    );
    assert!(report.error.unwrap().contains("pinned/x"));
    let row = report.row.unwrap();
    assert_eq!(row.outcome, ProofOutcome::Error);
    assert!(row.reason.unwrap().contains("changed during the session"));
    let rows = ledger::load_all(&fixture.root).0;
    let kill = fixture.config.flight.kill;
    let stats = stats_for_lane(&rows, "flight", &kill, 14, crate::clock::epoch_ms());
    assert_eq!(stats.outcomes.get("proved").copied().unwrap_or(0), 0);
    assert_eq!(stats.outcomes.get("refuted").copied().unwrap_or(0), 0);
    assert_eq!(stats.confirmed_bugs, 0);
}

#[test]
fn a_spec_module_added_during_a_cert_session_is_a_breach() {
    let fixture = Fixture::new();
    fixture.mode(CERT, "tamper-spec");
    let report = run_project(
        &fixture.config,
        &fixture.request(CERT, ProjectAction::Start),
    );
    assert_eq!(
        report.pinned_modified_during_session,
        [".code-proof/cert/New/NewSpec.lean"]
    );
    assert_eq!(report.row.unwrap().outcome, ProofOutcome::Error);
}

#[test]
fn cert_statements_and_spec_modules_are_owner_only() {
    let fixture = Fixture::new();
    let state = fixture.state(CERT);
    write(&state.join("statements.txt"), "Ring.Spec.foo_safe\n");
    write(&state.join("Ring/RingSpec.lean"), "def Pre := True\n");
    write(
        &state.join("Ring/RingProof.lean"),
        "theorem p : True := trivial\n",
    );
    write(&state.join(".lake/build/XSpec.lean"), "cache\n");
    let resume = fixture.request(CERT, ProjectAction::Start);
    assert!(!run_project(&fixture.config, &resume).pinned_changed);
    write(
        &state.join("Ring/RingProof.lean"),
        "-- proof work is the agent's\n",
    );
    let resume = fixture.request(CERT, ProjectAction::Resume);
    assert!(!run_project(&fixture.config, &resume).pinned_changed);
    write(&state.join("Ring/RingSpec.lean"), "def Pre := False\n");
    write(
        &state.join("statements.txt"),
        "Ring.Spec.foo_safe\nRing.Spec.bar\n",
    );
    let changed = run_project(&fixture.config, &resume);
    assert_eq!(
        changed.pinned_changed_paths,
        [
            ".code-proof/cert/Ring/RingSpec.lean",
            ".code-proof/cert/statements.txt"
        ]
    );
}

#[test]
fn a_refresh_never_touches_code_proof_state() {
    let fixture = Fixture::new();
    // The repository itself tracks a `.code-proof` tree at the root and
    // deeper: the refresh must not copy either over the workdir.
    commit(
        &fixture.root,
        &[
            (".code-proof/flight/NOTES.md", "from the repository\n"),
            ("pkg/.code-proof/x", "nested\n"),
        ],
    );
    let first = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    assert_eq!(first.status, "completed", "{:?}", first.error);
    let refresh = first.refresh.unwrap();
    assert!(refresh.created && refresh.files_written > 0);
    let work = fixture.workdir(FLIGHT);
    assert_eq!(
        std::fs::read_to_string(work.join("src/parser/a.c")).unwrap(),
        "int a;\n"
    );
    assert!(!work.join(".code-proof/flight/NOTES.md").exists());
    assert!(!work.join("pkg/.code-proof").exists());

    // Human and agent state, plus a file the agent made outside .code-proof.
    let state = fixture.state(FLIGHT);
    write(&state.join("NOTES.md"), "owner ruling: keep []\n");
    write(&state.join("Props/p.txt"), "property\n");
    write(&work.join("agent-note.txt"), "mine\n");
    write(&work.join("pkg/.code-proof/y"), "nested state\n");

    // The repository moves on: one file edited, one removed, one added, and
    // the tracked state files change too.
    std::fs::write(fixture.root.join("src/parser/a.c"), "int a2;\n").unwrap();
    git(&fixture.root, &["rm", "-q", "README.md"]);
    commit(
        &fixture.root,
        &[
            ("src/parser/b.c", "int b;\n"),
            (".code-proof/flight/NOTES.md", "changed upstream\n"),
            (".code-proof/flight/Props/upstream.txt", "never copied\n"),
        ],
    );
    let second = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(second.status, "completed", "{:?}", second.error);
    let refresh = second.refresh.unwrap();
    assert!(!refresh.created && !refresh.up_to_date);
    assert_eq!(refresh.files_removed, 1);
    assert_eq!(
        std::fs::read_to_string(work.join("src/parser/a.c")).unwrap(),
        "int a2;\n"
    );
    assert!(work.join("src/parser/b.c").is_file());
    assert!(!work.join("README.md").exists());
    // Everything under `.code-proof` is as the human and agent left it.
    assert_eq!(
        std::fs::read_to_string(state.join("NOTES.md")).unwrap(),
        "owner ruling: keep []\n"
    );
    assert_eq!(
        std::fs::read_to_string(state.join("Props/p.txt")).unwrap(),
        "property\n"
    );
    assert!(!state.join("Props/upstream.txt").exists());
    assert_eq!(
        std::fs::read_to_string(work.join("pkg/.code-proof/y")).unwrap(),
        "nested state\n"
    );
    assert_eq!(
        std::fs::read_to_string(work.join("agent-note.txt")).unwrap(),
        "mine\n"
    );
    // A third session at the same revision exports nothing.
    let third = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert!(third.refresh.unwrap().up_to_date);
}

#[test]
fn a_refresh_refuses_to_write_through_a_symbolic_link() {
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    let work = fixture.workdir(FLIGHT);
    std::fs::create_dir_all(&work).unwrap();
    std::os::unix::fs::symlink(outside.path(), work.join("src")).unwrap();
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    assert_eq!(report.status, "refresh_failed");
    assert!(report.error.unwrap().contains("symbolic link"));
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    assert_eq!(fixture.invocations(FLIGHT), 0);
}

#[test]
fn project_workdirs_are_ignored_by_git_and_survive_the_run_sweep() {
    let fixture = Fixture::new();
    run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    // The projects directory ignores itself, so the main checkout stays clean.
    assert_eq!(
        git(
            &fixture.root,
            &["status", "--porcelain", "--untracked-files=all"]
        )
        .lines()
        .filter(|line| line.contains(".aethyme/proof-projects"))
        .count(),
        0
    );
    let old = std::time::SystemTime::now() + std::time::Duration::from_secs(3 * 86_400);
    crate::proof_lane::sweep::sweep_old_runs(&fixture.root, old);
    assert!(fixture.workdir(FLIGHT).join("src/parser/a.c").is_file());
}

#[test]
fn what_an_adapter_claims_is_reported_but_never_decides_the_state() {
    let fixture = Fixture::new();
    fixture.mode(FLIGHT, "claims");
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    let claims = report.adapter_claims.unwrap();
    assert_eq!(claims.state.as_deref(), Some("idle"));
    assert_eq!(claims.open_decisions, ["D9 something"]);
    assert_eq!(claims.pinned_digest.as_deref(), Some("abc"));
    assert!(report.open_decisions.is_empty());
    assert_eq!(report.state_after, Some(ProjectState::Idle));
    assert_ne!(report.row.unwrap().pinned_digest.as_deref(), Some("abc"));
}

#[test]
fn disabled_lanes_cost_nothing() {
    let fixture = Fixture::new();
    let mut config = fixture.config.clone();
    config.flight.enabled = false;
    config.cert.enabled = false;
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let report = run_project(&config, &fixture.request(FLIGHT, ProjectAction::Start));
        assert_eq!(report.status, "disabled");
        assert_eq!(
            run_project(&config, &fixture.request(CERT, ProjectAction::Resume)).status,
            "disabled"
        );
        let list = list_projects(&config, &fixture.root, FLIGHT);
        assert!(!list.enabled && list.projects.is_empty());
        let status = crate::proof_lane::status(&config, &fixture.root, &fixture.root, "HEAD", None);
        assert!(status.projects.is_empty());
    }
    assert!(!fixture.root.join(".aethyme").exists());
    assert!(recorder.totals().1.is_empty(), "{:?}", recorder.totals().1);
}

#[test]
fn a_session_records_its_spans_and_proof_status_lists_the_project() {
    let fixture = Fixture::new();
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let report = run_project(
            &fixture.config,
            &fixture.request(FLIGHT, ProjectAction::Start),
        );
        assert_eq!(report.status, "completed", "{:?}", report.error);
    }
    let spans: Vec<String> = recorder.totals().1.into_keys().collect();
    for wanted in [
        "proof_project_state",
        "proof_project_refresh",
        "proof_project_session",
        "proof_project_digest",
    ] {
        assert!(
            spans.iter().any(|name| name == wanted),
            "{wanted} in {spans:?}"
        );
    }
    let status =
        crate::proof_lane::status(&fixture.config, &fixture.root, &fixture.root, "HEAD", None);
    assert_eq!(status.projects.len(), 2);
    let flight = status.projects.iter().find(|p| p.lane == FLIGHT).unwrap();
    assert_eq!(flight.state, ProjectState::Idle);
    assert!(
        flight
            .workdir
            .ends_with(".aethyme/proof-projects/flight/parser")
    );
    assert!(flight.head.is_some() && flight.last_session.is_some());
}

#[test]
fn stats_and_the_ledger_are_per_lane() {
    let fixture = Fixture::new();
    let now = crate::clock::epoch_ms();
    let mut refuted = lane_row("flight", ProofOutcome::Refuted, 1_000, now);
    refuted.replayed = true;
    let rows = vec![
        refuted,
        lane_row("flight", ProofOutcome::Proved, 2_000, now),
        lane_row("cert", ProofOutcome::Proved, 7_000, now),
        row("breeze-symbol", "d", ProofOutcome::Proved, now),
    ];
    ledger::append(&fixture.root, &rows).unwrap();
    let kill = fixture.config.flight.kill;
    let flight = stats_for_lane(&rows, "flight", &kill, 14, now);
    assert_eq!(
        (flight.lane.as_str(), flight.targets, flight.confirmed_bugs),
        ("flight", 2, 1)
    );
    assert_eq!(flight.tokens_in, 3_000);
    let cert = stats_for_lane(&rows, "cert", &kill, 14, now);
    assert_eq!(
        (cert.targets, cert.confirmed_bugs, cert.tokens_in),
        (1, 0, 7_000)
    );
    // The per-diff lane's view of the ledger never sees project rows.
    let (breeze, invalid) = ledger::load(&fixture.root);
    assert_eq!((breeze.len(), invalid), (1, 0));
    assert_eq!(ledger::load_all(&fixture.root).0.len(), 4);
}

#[test]
fn a_ledger_row_without_a_lane_reads_as_breeze() {
    let fixture = Fixture::new();
    let mut legacy = serde_json::to_value(row("s", "d", ProofOutcome::Proved, NOON_MS)).unwrap();
    legacy.as_object_mut().unwrap().remove("lane");
    let path = ledger::ledger_path(&fixture.root);
    write(&path, &format!("{legacy}\n"));
    let (rows, invalid) = ledger::load(&fixture.root);
    assert_eq!((rows.len(), invalid), (1, 0));
    assert_eq!(rows[0].lane, "breeze");
    assert!(rows[0].project.is_none() && !rows[0].pinned_changed);
}
