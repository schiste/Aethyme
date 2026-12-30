//! `broker advanced deliveries`, pinned by its exact output, the rows it
//! leaves behind and the order in which it refuses.
//!
//! The library seeds the outboxes with fake providers; the CLI then runs
//! against that repository. Nothing reaches GitHub or a real terminal.
#![cfg(unix)]

use std::collections::VecDeque;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;

mod common;

use aethyme_broker::{
    Chau7Tab, DeliveryStatus, NewSession, PullRequestActivityKind, PullRequestActivityMetadata,
    PullRequestSnapshot, PullRequestWatchError, PullRequestWatchProvider, PullRequestWatchRequest,
    REPOSITORY_DELIVERY_ID_BASE, RepositoryDeliveryPolicy, RepositoryPullRequest,
    RepositoryWatchOptions, RepositoryWatchProvider, SessionOrigin, SessionStatus, dispatch_action,
};
use common::{FixtureBroker, FixtureRepository, open_fixture_repository_broker};
use serde_json::json;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
const REPO_ID: i64 = REPOSITORY_DELIVERY_ID_BASE + 1;

struct Snapshots(Mutex<VecDeque<PullRequestSnapshot>>);

impl PullRequestWatchProvider for Snapshots {
    fn inspect(
        &self,
        _request: &PullRequestWatchRequest,
    ) -> Result<PullRequestSnapshot, PullRequestWatchError> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| PullRequestWatchError::Provider("fixture exhausted".into()))
    }
}

struct Listing;

impl RepositoryWatchProvider for Listing {
    fn list_open(
        &self,
        _repository: &str,
        _limit: usize,
    ) -> Result<Vec<RepositoryPullRequest>, PullRequestWatchError> {
        Ok(vec![RepositoryPullRequest {
            number: 42,
            title: "Review me".into(),
            author: Some("reviewer".into()),
            url: Some("https://github.com/owner/repo/pull/42".into()),
            head_sha: "b".repeat(40),
            is_draft: false,
        }])
    }
}

fn snapshot(comments: &[&str]) -> PullRequestSnapshot {
    PullRequestSnapshot {
        number: 7,
        title: "Review me".into(),
        url: "https://github.com/Owner/Repo/pull/7".into(),
        state: "open".into(),
        target_branch: "main".into(),
        head_branch: "feature".into(),
        head_sha: "a".repeat(40),
        is_draft: false,
        created_at_ms: None,
        merged_at_ms: None,
        activities: comments
            .iter()
            .map(|id| PullRequestActivityMetadata {
                kind: PullRequestActivityKind::Comment,
                provider_id: (*id).into(),
                author: Some("reviewer".into()),
                state: None,
                url: Some(format!("https://example.test/{id}")),
                updated_at: Some("2026-09-02T10:00:00Z".into()),
            })
            .collect(),
    }
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
}

fn repository() -> FixtureRepository {
    let root = FixtureRepository::new();
    git(root.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(root.path().join("README.md"), "test\n").unwrap();
    git(root.path(), &["add", "README.md"]);
    git(root.path(), &["commit", "-qm", "initial"]);
    root
}

fn command(root: &FixtureRepository, args: &[&str]) -> Command {
    let mut full = vec!["advanced", "deliveries"];
    full.extend_from_slice(args);
    let mut command = common::broker_cli_for_fixture(CLI, &full, root.path());
    command.current_dir(root.path());
    command
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// The command succeeded; its whole standard output.
fn succeeded(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        String::from_utf8_lossy(&output.stderr)
    );
    stdout(&output)
}

fn refused(output: Output, code: i32, message: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{stderr}");
    assert_eq!(stdout(&output), "");
    assert!(
        stderr.ends_with(&format!("Error: {message}\n")),
        "expected {message:?}, got {stderr:?}"
    );
}

fn pretty<T: serde::Serialize>(value: &T) -> String {
    format!("{}\n", serde_json::to_string_pretty(value).unwrap())
}

struct Fixture {
    root: FixtureRepository,
    broker: FixtureBroker,
    session: i64,
}

impl Fixture {
    fn new() -> Self {
        let root = repository();
        let mut broker = open_fixture_repository_broker(&root).unwrap();
        let session = broker
            .store()
            .register_session(&NewSession {
                worktree_path: root.path().display().to_string(),
                branch: "main".into(),
                origin: SessionOrigin::Adopted,
                task: Some("watch review".into()),
                diff_base: Some("a".repeat(40)),
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap()
            .id;
        Self {
            root,
            broker,
            session,
        }
    }

    fn pr_watch(&mut self) -> i64 {
        let provider = Snapshots(Mutex::new(VecDeque::from([snapshot(&["C1"])])));
        self.broker
            .start_pull_request_watch(
                self.session,
                "Owner/Repo",
                7,
                vec![PullRequestActivityKind::Comment],
                60,
                &provider,
                1_000,
            )
            .unwrap()
            .id
    }

    /// One pending pull-request delivery, id 1.
    fn pr_delivery(&mut self, adapter: &str) {
        let watch = self.pr_watch();
        self.broker
            .subscribe_pull_request_delivery(
                watch,
                adapter,
                "recipient-1",
                aethyme_broker::DeliveryPolicy::Notify,
                2_000,
            )
            .unwrap();
        let provider = Snapshots(Mutex::new(VecDeque::from([snapshot(&["C1", "C2"])])));
        self.broker
            .poll_pull_request_watch(watch, &provider, 61_000)
            .unwrap();
    }

    fn repo_watch(&mut self) -> i64 {
        self.broker
            .start_repository_watch(
                self.session,
                "owner/repo",
                &RepositoryWatchOptions {
                    include_existing: true,
                    ..Default::default()
                },
                &Listing,
                1_000,
            )
            .unwrap()
            .id
    }

    /// One pending repository delivery, id `REPO_ID`.
    fn repo_delivery(&mut self, adapter: &str) {
        let watch = self.repo_watch();
        self.broker
            .subscribe_repository_delivery(
                watch,
                adapter,
                "recipient-2",
                RepositoryDeliveryPolicy::Review,
                2_000,
            )
            .unwrap();
        let provider = Snapshots(Mutex::new(VecDeque::new()));
        let tick = self
            .broker
            .tick_repository_watches(&Listing, &provider, 61_000, 1)
            .unwrap();
        assert_eq!(tick.event_count, 1);
    }

    fn run(&self, args: &[&str]) -> Output {
        command(&self.root, args).output().unwrap()
    }

    fn run_with_stdin(&self, args: &[&str], input: &[u8]) -> Output {
        let mut child = command(&self.root, args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    fn worktree(&self) -> String {
        self.root.path().display().to_string()
    }

    fn tabs(&self, branch: &str, status: &str, mcp: bool) -> String {
        json!([{
            "tab_id": "tab_9",
            "tab_name": "agent",
            "cwd": self.worktree(),
            "repo_name": "Fixture",
            "git_branch": branch,
            "ai_provider": "claude",
            "status": status,
            "is_mcp_controlled": mcp,
        }])
        .to_string()
    }

    fn tabs_file(&self, contents: &str) -> String {
        let path = self.root.path().join(".git/tabs.json");
        std::fs::write(&path, contents).unwrap();
        path.display().to_string()
    }

    /// `(status, generation, attempts, last error)` of every delivery.
    fn rows(&mut self) -> Vec<(DeliveryStatus, i64, i64, Option<String>)> {
        let mut rows: Vec<_> = self
            .broker
            .delivery_outbox(None, true)
            .unwrap()
            .into_iter()
            .map(|item| {
                (
                    item.status,
                    item.generation,
                    item.attempt_count,
                    item.last_error_code,
                )
            })
            .collect();
        rows.extend(
            self.broker
                .repository_delivery_outbox(None, true)
                .unwrap()
                .into_iter()
                .map(|item| {
                    (
                        item.status,
                        item.generation,
                        item.attempt_count,
                        item.last_error_code,
                    )
                }),
        );
        rows
    }

    fn close_session(&mut self) {
        self.broker
            .store()
            .set_session_status(self.session, SessionStatus::Closed, None)
            .unwrap();
    }

    fn sql(&self, statement: &str) {
        let db = rusqlite::Connection::open(self.root.path().join(".aethyme/broker.db")).unwrap();
        db.execute_batch(statement).unwrap();
    }

    fn context(&mut self) -> (Option<String>, Option<String>, Option<String>) {
        let session = self.broker.store().session(self.session).unwrap();
        (
            session.repository_name,
            session.tab_name,
            session.ai_provider,
        )
    }

    fn dispatch(&self, tabs: &str, extra: &[&str]) -> Output {
        let file = self.tabs_file(tabs);
        let mut args = vec!["dispatch", "--worker", "w1", "--tabs-file", &file];
        args.extend_from_slice(extra);
        self.run(&args)
    }
}

/// Each refusal that reads only the arguments, in precedence order: the first
/// missing or wrong flag is the one named, and no database is created.
#[test]
fn argument_refusals_name_the_first_problem_before_the_broker_opens() {
    let root = repository();
    let cases: &[(&[&str], &str)] = &[
        (
            &[],
            "deliveries requires subscribe, list, claim, or complete",
        ),
        (
            &["bogus"],
            "unknown deliveries action \"bogus\" — expected subscribe, list, claim, or complete",
        ),
        (&["dispatch"], "deliveries dispatch requires --worker <id>"),
        (
            &["resolve-tab"],
            "deliveries resolve-tab requires --session <id>",
        ),
        (
            &["subscribe"],
            "deliveries subscribe requires --adapter <name>",
        ),
        (
            &["subscribe", "--adapter", "a"],
            "deliveries subscribe requires --target <opaque-id>",
        ),
        (
            &[
                "subscribe",
                "--adapter",
                "a",
                "--target",
                "t",
                "--watch",
                "1",
                "--repo-watch",
                "1",
                "--policy",
                "bogus",
            ],
            "deliveries subscribe takes --watch <pr-watch-id> or --repo-watch <repo-watch-id>, not both",
        ),
        (
            &[
                "subscribe",
                "--adapter",
                "a",
                "--target",
                "t",
                "--repo-watch",
                "1",
                "--policy",
                "bogus",
            ],
            "unknown repository delivery policy \"bogus\"; expected notify or review",
        ),
        (
            &[
                "subscribe",
                "--adapter",
                "a",
                "--target",
                "t",
                "--policy",
                "review",
            ],
            "deliveries subscribe requires --watch <pr-watch-id> or --repo-watch <repo-watch-id>",
        ),
        (
            &[
                "subscribe",
                "--adapter",
                "a",
                "--target",
                "t",
                "--watch",
                "1",
                "--policy",
                "review",
            ],
            "--policy review applies to repository watches; use --repo-watch <id>, or review-and-push for a PR watch",
        ),
        (
            &[
                "subscribe",
                "--adapter",
                "a",
                "--target",
                "t",
                "--watch",
                "1",
                "--policy",
                "bogus",
            ],
            "unknown delivery policy \"bogus\"; expected notify, resume, or review-and-push",
        ),
        (&["claim"], "deliveries claim requires --adapter <name>"),
        (
            &["claim", "--adapter", "a"],
            "deliveries claim requires --worker <id>",
        ),
        (
            &["complete"],
            "deliveries complete requires --id <delivery-id>",
        ),
        (
            &["complete", "--id", "1"],
            "deliveries complete requires --worker <id>",
        ),
        (
            &["complete", "--id", "1", "--worker", "w"],
            "deliveries complete requires --generation <n>",
        ),
        (
            &[
                "complete",
                "--id",
                "1",
                "--worker",
                "w",
                "--generation",
                "1",
            ],
            "deliveries complete requires --outcome delivered|retry|failed",
        ),
        (
            &[
                "complete",
                "--id",
                "1",
                "--worker",
                "w",
                "--generation",
                "1",
                "--outcome",
                "lost",
            ],
            "deliveries complete requires --outcome delivered|retry|failed",
        ),
    ];
    for (args, message) in cases {
        refused(command(&root, args).output().unwrap(), 1, message);
    }
    assert!(!root.path().join(".aethyme/broker.db").exists());
}

#[test]
fn dispatch_with_nothing_pending_says_so() {
    let fixture = Fixture::new();
    assert_eq!(
        succeeded(fixture.run(&["dispatch", "--worker", "w1"])),
        "no delivery pending for adapter chau7\n"
    );
    assert_eq!(
        succeeded(fixture.run(&["dispatch", "--worker", "w1", "--adapter", "other"])),
        "no delivery pending for adapter other\n"
    );
    assert_eq!(
        succeeded(fixture.run(&["dispatch", "--worker", "w1", "--json"])),
        "{\"claimed\":false}\n"
    );
    refused(
        fixture.run(&["dispatch", "--worker", "w1", "--seconds", "5"]),
        1,
        "invalid delivery request: claim duration must be between 15 and 900 seconds",
    );
}

#[test]
fn dispatch_sends_to_a_ready_tab_and_leaves_the_claim_open() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    let worker = "w 1";
    let file = fixture.tabs_file(&fixture.tabs("main", "idle", true));
    assert_eq!(
        succeeded(fixture.run(&["dispatch", "--worker", worker, "--tabs-file", &file])),
        "send delivery 1 to tab_9\n  complete with: aethyme broker advanced deliveries \
         complete --id 1 --worker 'w 1' --generation 1 --outcome delivered\n"
    );
    assert_eq!(fixture.rows(), [(DeliveryStatus::Claimed, 1, 1, None)]);
    assert_eq!(
        fixture.context(),
        (
            Some("Fixture".into()),
            Some("agent".into()),
            Some("claude".into())
        )
    );
}

/// The pull-request outbox is drained before the repository one, and the tab
/// snapshot may arrive on standard input.
#[test]
fn dispatch_json_reports_the_action_for_each_outbox_in_turn() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    fixture.repo_delivery("chau7");
    let tabs = fixture.tabs("main", "waitingForInput", false);
    let parsed: Vec<Chau7Tab> = serde_json::from_str(&tabs).unwrap();
    for (id, source) in [(1, "pull_request"), (REPO_ID, "repository")] {
        let output = succeeded(
            fixture.run_with_stdin(&["dispatch", "--worker", "w1", "--json"], tabs.as_bytes()),
        );
        let report: serde_json::Value = serde_json::from_str(&output).unwrap();
        let prompt = report["action"]["prompt"].as_str().unwrap();
        let needle = if source == "repository" {
            "owner/repo#42"
        } else {
            "Owner/Repo"
        };
        assert!(prompt.contains(needle), "{prompt}");
        let action = dispatch_action(&parsed, &fixture.worktree(), "main", prompt);
        assert_eq!(
            output,
            pretty(&json!({
                "claimed": true,
                "delivery_id": id,
                "generation": 1,
                "session_id": fixture.session,
                "source": source,
                "action": action,
            }))
        );
    }
    assert_eq!(
        fixture.rows(),
        [
            (DeliveryStatus::Claimed, 1, 1, None),
            (DeliveryStatus::Claimed, 1, 1, None)
        ]
    );
}

#[test]
fn dispatch_defers_a_busy_tab_and_completes_the_claim_as_a_retry() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    let tabs = fixture.tabs("main", "running", false);
    assert_eq!(
        succeeded(fixture.dispatch(&tabs, &[])),
        "deferred delivery 1: tab is mid-turn; delivering now would interrupt it\n"
    );
    assert_eq!(
        fixture.rows(),
        [(DeliveryStatus::Pending, 1, 1, Some("tab_not_ready".into()))]
    );
    assert_eq!(fixture.context().1, Some("agent".into()));
}

#[test]
fn dispatch_defers_when_no_tab_holds_the_worktree() {
    let mut fixture = Fixture::new();
    fixture.repo_delivery("chau7");
    let output = succeeded(fixture.dispatch("[]", &["--json"]));
    let why = format!("no tab is running {}", fixture.worktree());
    assert_eq!(
        output,
        pretty(&json!({
            "claimed": true,
            "delivery_id": REPO_ID,
            "generation": 1,
            "session_id": fixture.session,
            "source": "repository",
            "action": {"action": "defer", "tab_id": "", "why": why},
        }))
    );
    assert_eq!(
        fixture.rows(),
        [(DeliveryStatus::Pending, 1, 1, Some("tab_not_ready".into()))]
    );
    assert_eq!(fixture.context(), (None, None, None));
}

#[test]
fn dispatch_abandons_a_tab_that_takes_no_input() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    let tabs = fixture.tabs("main", "exited", false);
    assert_eq!(
        succeeded(fixture.dispatch(&tabs, &[])),
        "abandoned delivery 1: tab tab_9 is not accepting input\n"
    );
    assert_eq!(
        fixture.rows(),
        [(
            DeliveryStatus::Failed,
            1,
            1,
            Some("tab_unresolvable".into())
        )]
    );
}

/// The claim happens before the snapshot is read, so an unreadable snapshot
/// leaves the delivery claimed.
#[test]
fn dispatch_reads_the_tab_snapshot_after_claiming() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    let missing = fixture.root.path().join("absent.json");
    refused(
        fixture.run(&[
            "dispatch",
            "--worker",
            "w1",
            "--tabs-file",
            missing.to_str().unwrap(),
        ]),
        1,
        &format!(
            "cannot read {}: No such file or directory (os error 2)",
            missing.display()
        ),
    );
    assert_eq!(fixture.rows(), [(DeliveryStatus::Claimed, 1, 1, None)]);
}

#[test]
fn a_snapshot_that_is_not_a_tab_list_is_refused() {
    let parse = serde_json::from_str::<Vec<Chau7Tab>>("{}")
        .unwrap_err()
        .to_string();
    let message = format!("tab snapshot is not a Chau7 tab_list array: {parse}");
    let unreadable = "cannot read tabs from stdin: stream did not contain valid UTF-8";

    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    refused(fixture.dispatch("{}", &[]), 1, &message);

    let session = fixture.session.to_string();
    let resolve = ["resolve-tab", "--session", &session];
    refused(fixture.run_with_stdin(&resolve, b"{}"), 1, &message);
    refused(fixture.run_with_stdin(&resolve, &[0xff]), 1, unreadable);
    let missing = fixture.root.path().join("absent.json");
    refused(
        fixture.run(&[
            "resolve-tab",
            "--session",
            &session,
            "--tabs-file",
            missing.to_str().unwrap(),
        ]),
        1,
        &format!(
            "cannot read {}: No such file or directory (os error 2)",
            missing.display()
        ),
    );
    let mut dispatch = Fixture::new();
    dispatch.pr_delivery("chau7");
    refused(
        dispatch.run_with_stdin(&["dispatch", "--worker", "w1"], &[0xff]),
        1,
        unreadable,
    );
}

#[test]
fn resolve_tab_prints_the_resolution_and_records_the_tab() {
    let mut fixture = Fixture::new();
    let session = fixture.session.to_string();
    let file = fixture.tabs_file(&fixture.tabs("main", "idle", true));
    let base = ["resolve-tab", "--session", &session, "--tabs-file", &file];
    assert_eq!(
        succeeded(fixture.run(&base)),
        format!("session {session} -> tab_9 (Ready, mcp-controlled)\n")
    );
    assert_eq!(fixture.context().0, Some("Fixture".into()));

    fixture.tabs_file(&fixture.tabs("main", "running", false));
    assert_eq!(
        succeeded(fixture.run(&base)),
        format!("session {session} -> tab_9 (Busy)\n")
    );
    let mut as_json = base.to_vec();
    as_json.push("--json");
    assert_eq!(
        succeeded(fixture.run(&as_json)),
        pretty(&json!({"resolved": {
            "tab_id": "tab_9",
            "readiness": "busy",
            "mcp_controlled": false,
        }}))
    );
}

#[test]
fn a_refused_resolution_exits_two_and_records_nothing() {
    let mut fixture = Fixture::new();
    let session = fixture.session.to_string();
    let file = fixture.tabs_file("[]");
    let base = ["resolve-tab", "--session", &session, "--tabs-file", &file];
    let worktree = fixture.worktree();

    let text = fixture.run(&base);
    assert_eq!(text.status.code(), Some(2));
    assert_eq!(
        stdout(&text),
        format!("refused: NoTabForWorktree {{ worktree: {worktree:?} }}\n")
    );

    let mut as_json = base.to_vec();
    as_json.push("--json");
    let report = fixture.run(&as_json);
    assert_eq!(report.status.code(), Some(2));
    assert_eq!(
        stdout(&report),
        pretty(&json!({"refused": {
            "reason": "no_tab_for_worktree",
            "worktree": worktree,
        }}))
    );
    assert_eq!(fixture.context(), (None, None, None));
}

#[test]
fn resolve_tab_for_an_unknown_session_fails_before_reading_the_snapshot() {
    let fixture = Fixture::new();
    refused(
        fixture.run(&[
            "resolve-tab",
            "--session",
            "999",
            "--tabs-file",
            "/nonexistent/tabs.json",
        ]),
        1,
        "no session with id 999",
    );
}

#[test]
fn subscribe_to_a_pull_request_watch_prints_the_subscription() {
    let mut fixture = Fixture::new();
    let watch = fixture.pr_watch().to_string();
    let subscribe = [
        "subscribe",
        "--watch",
        &watch,
        "--adapter",
        "chau7",
        "--target",
        "tab_9",
    ];
    assert_eq!(
        succeeded(fixture.run(&subscribe)),
        format!(
            "Delivery subscription 1: watch {watch}, adapter chau7, target tab_9, policy notify.\n"
        )
    );
    let mut as_json = subscribe.to_vec();
    as_json.extend(["--policy", "review-and-push", "--json"]);
    let output = succeeded(fixture.run(&as_json));
    let subscription: aethyme_broker::DeliverySubscription = serde_json::from_str(&output).unwrap();
    assert_eq!(
        subscription.policy,
        aethyme_broker::DeliveryPolicy::ReviewAndPush
    );
    assert_eq!(output, pretty(&subscription));
}

#[test]
fn subscribe_to_a_repository_watch_prints_the_subscription() {
    let mut fixture = Fixture::new();
    let watch = fixture.repo_watch().to_string();
    let subscribe = [
        "subscribe",
        "--repo-watch",
        &watch,
        "--adapter",
        "chau7",
        "--target",
        "tab_9",
    ];
    assert_eq!(
        succeeded(fixture.run(&subscribe)),
        format!(
            "Repository delivery subscription 1: repository watch {watch}, adapter chau7, \
             target tab_9, policy review.\n"
        )
    );
    let mut as_json = subscribe.to_vec();
    as_json.extend(["--policy", "notify", "--json"]);
    let output = succeeded(fixture.run(&as_json));
    let subscription: aethyme_broker::RepositoryDeliverySubscription =
        serde_json::from_str(&output).unwrap();
    assert_eq!(subscription.policy, RepositoryDeliveryPolicy::Notify);
    assert_eq!(output, pretty(&subscription));
}

#[test]
fn list_prints_both_outboxes_in_order() {
    let mut fixture = Fixture::new();
    assert_eq!(
        succeeded(fixture.run(&["list"])),
        "No delivery outbox items.\n"
    );
    assert_eq!(succeeded(fixture.run(&["list", "--json"])), "[]\n");

    fixture.pr_delivery("chau7");
    fixture.repo_delivery("other");
    let items = fixture.broker.delivery_outbox(None, true).unwrap();
    let repository = fixture
        .broker
        .repository_delivery_outbox(None, true)
        .unwrap();
    let pr_line = format!(
        "Delivery 1: batch {}, subscription 1, pending, generation 0, attempts 0\n",
        items[0].batch_id
    );
    let repo_line = format!(
        "Delivery {REPO_ID}: repository event {}, subscription 1, pending, generation 0, attempts 0\n",
        repository[0].event_id
    );
    assert_eq!(
        succeeded(fixture.run(&["list"])),
        format!("{pr_line}{repo_line}")
    );
    assert_eq!(
        succeeded(fixture.run(&["list", "--adapter", "other"])),
        repo_line
    );
    assert_eq!(
        succeeded(fixture.run(&["list", "--json"])),
        pretty(&vec![
            serde_json::to_value(&items[0]).unwrap(),
            serde_json::to_value(&repository[0]).unwrap(),
        ])
    );
}

#[test]
fn claim_prints_the_pull_request_delivery_before_the_repository_one() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    fixture.repo_delivery("chau7");
    let claim = ["claim", "--adapter", "chau7", "--worker", "w1"];
    assert_eq!(
        succeeded(fixture.run(&claim)),
        "Claimed delivery 1 generation 1 for recipient-1. Use --json to read its structured \
         envelope and prompt.\n"
    );
    assert_eq!(
        succeeded(fixture.run(&claim)),
        format!(
            "Claimed delivery {REPO_ID} generation 1 for recipient-2. Use --json to read its \
             structured envelope and prompt.\n"
        )
    );
    assert_eq!(
        succeeded(fixture.run(&claim)),
        "No pending delivery for adapter chau7.\n"
    );
    let mut as_json = claim.to_vec();
    as_json.push("--json");
    assert_eq!(
        succeeded(fixture.run(&as_json)),
        format!(
            "{{\n  \"schema_version\": {},\n  \"adapter\": \"chau7\",\n  \"worker\": \"w1\",\n  \
             \"delivery\": null\n}}\n",
            aethyme_broker::DELIVERY_ADAPTER_PROTOCOL_VERSION
        )
    );
}

#[test]
fn claim_json_carries_the_whole_envelope() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    fixture.repo_delivery("chau7");
    let claim = [
        "claim",
        "--adapter",
        "chau7",
        "--worker",
        "w1",
        "--seconds",
        "60",
        "--json",
    ];
    let version = aethyme_broker::DELIVERY_ADAPTER_PROTOCOL_VERSION;
    let first = succeeded(fixture.run(&claim));
    assert!(
        first.starts_with(&format!(
            "{{\n  \"schema_version\": {version},\n  \"adapter\": \"chau7\",\n  \
             \"worker\": \"w1\",\n  \"delivery\": {{\n"
        )),
        "{first}"
    );
    let report: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(report["delivery"]["item"]["id"], 1);
    assert_eq!(report["delivery"]["item"]["claimed_by"], "w1");
    assert_eq!(report["delivery"]["subscription"]["target"], "recipient-1");

    let second = succeeded(fixture.run(&claim));
    let envelope = fixture
        .broker
        .repository_delivery_envelope(REPO_ID)
        .unwrap();
    assert_eq!(
        second,
        pretty(&json!({
            "schema_version": version,
            "claimed": true,
            "delivery": envelope,
        }))
    );
}

#[test]
fn claim_refuses_a_duration_out_of_range() {
    let fixture = Fixture::new();
    refused(
        fixture.run(&[
            "claim",
            "--adapter",
            "chau7",
            "--worker",
            "w1",
            "--seconds",
            "901",
        ]),
        1,
        "invalid delivery request: claim duration must be between 15 and 900 seconds",
    );
}

#[test]
fn complete_settles_a_delivery_in_either_outbox() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    fixture.repo_delivery("chau7");
    let claim = ["claim", "--adapter", "chau7", "--worker", "w1"];
    succeeded(fixture.run(&claim));
    succeeded(fixture.run(&claim));

    let repo_id = REPO_ID.to_string();
    let complete = |id: &str, generation: &str, extra: &[&str]| {
        let mut args = vec![
            "complete",
            "--id",
            id,
            "--worker",
            "w1",
            "--generation",
            generation,
        ];
        args.extend_from_slice(extra);
        fixture.run(&args)
    };
    refused(
        complete("1", "9", &["--outcome", "delivered"]),
        1,
        "delivery outbox claim changed for item 1; expected worker \"w1\" generation 9",
    );
    refused(
        complete(&repo_id, "9", &["--outcome", "delivered"]),
        1,
        &format!(
            "delivery outbox claim changed for item {REPO_ID}; expected worker \"w1\" generation 9"
        ),
    );
    assert_eq!(
        succeeded(complete(
            "1",
            "1",
            &["--outcome", "retry", "--error-code", "busy"]
        )),
        "Delivery 1 is pending.\n"
    );
    assert_eq!(
        succeeded(complete(
            &repo_id,
            "1",
            &["--outcome", "failed", "--error-code", "gone"]
        )),
        format!("Delivery {REPO_ID} is failed.\n")
    );
    assert_eq!(
        fixture.rows(),
        [
            (DeliveryStatus::Pending, 1, 1, Some("busy".into())),
            (DeliveryStatus::Failed, 1, 1, Some("gone".into()))
        ]
    );
}

#[test]
fn complete_json_prints_the_stored_item() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    fixture.repo_delivery("chau7");
    let claim = ["claim", "--adapter", "chau7", "--worker", "w1"];
    succeeded(fixture.run(&claim));
    succeeded(fixture.run(&claim));

    for id in [1, REPO_ID] {
        let id = id.to_string();
        let output = succeeded(fixture.run(&[
            "complete",
            "--id",
            &id,
            "--worker",
            "w1",
            "--generation",
            "1",
            "--outcome",
            "delivered",
            "--json",
        ]));
        let expected = if id == "1" {
            pretty(&fixture.broker.delivery_outbox(None, true).unwrap()[0])
        } else {
            pretty(
                &fixture
                    .broker
                    .repository_delivery_outbox(None, true)
                    .unwrap()[0],
            )
        };
        assert_eq!(output, expected);
    }
    // Completed rows leave the default listing and stay in the full one.
    assert_eq!(
        succeeded(fixture.run(&["list"])),
        "No delivery outbox items.\n"
    );
    assert_eq!(
        succeeded(fixture.run(&["list", "--all"])).lines().count(),
        2
    );
}

const RETIRED: &str = "owner_session_closed";
const CLAIM: [&str; 5] = ["claim", "--adapter", "chau7", "--worker", "w1"];

/// A watch pauses when its session closes; what it queued before that must not
/// reach the target afterwards.
#[test]
fn a_closed_session_retires_its_pending_deliveries_instead_of_sending_them() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    fixture.repo_delivery("chau7");
    fixture.close_session();
    assert_eq!(
        succeeded(fixture.run(&CLAIM)),
        "No pending delivery for adapter chau7.\n"
    );
    let retired = (DeliveryStatus::Failed, 0, 0, Some(RETIRED.to_string()));
    assert_eq!(fixture.rows(), [retired.clone(), retired]);
}

#[test]
fn a_poll_that_finds_the_session_closed_retires_what_was_queued() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    fixture.repo_delivery("chau7");
    fixture.close_session();
    let none = Snapshots(Mutex::new(VecDeque::new()));
    let watch = fixture.broker.pull_request_watches(false).unwrap()[0].id;
    fixture
        .broker
        .poll_pull_request_watch(watch, &none, 200_000)
        .unwrap_err();
    fixture
        .broker
        .tick_repository_watches(&Listing, &none, 9_000_000, 1)
        .unwrap();
    let retired = (DeliveryStatus::Failed, 0, 0, Some(RETIRED.to_string()));
    assert_eq!(fixture.rows(), [retired.clone(), retired]);
}

/// Only a closed session retires: a paused watch keeps its queue, and a worker
/// that already holds a delivery may finish it.
#[test]
fn a_paused_watch_and_a_held_claim_keep_their_deliveries() {
    let mut fixture = Fixture::new();
    fixture.pr_delivery("chau7");
    fixture.repo_delivery("chau7");
    fixture.sql(
        "UPDATE pull_request_watches SET status = 'paused';
         UPDATE repository_watches SET status = 'paused';",
    );
    assert!(succeeded(fixture.run(&CLAIM)).starts_with("Claimed delivery 1 "));
    fixture.close_session();
    succeeded(fixture.run(&CLAIM));
    assert_eq!(
        fixture.rows(),
        [
            (DeliveryStatus::Claimed, 1, 1, None),
            (DeliveryStatus::Failed, 0, 0, Some(RETIRED.into())),
        ]
    );
    succeeded(fixture.run(&[
        "complete",
        "--id",
        "1",
        "--worker",
        "w1",
        "--generation",
        "1",
        "--outcome",
        "delivered",
    ]));
    assert_eq!(fixture.rows()[0].0, DeliveryStatus::Delivered);
}
