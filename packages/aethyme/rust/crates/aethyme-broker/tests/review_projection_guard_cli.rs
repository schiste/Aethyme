//! `review run` projects the review record onto a pull request through the
//! coordinated GitHub lane, and every write it emits has to pass the #566 ref
//! guard without an acknowledgement: creating the Aethyme comment, editing it
//! in place, creating a missing label and adding labels.
//!
//! The comment edit used `api --method PATCH repos/{owner}/{repo}/...`, which
//! the guard cannot vouch for, so after #566 a projection created its comment
//! once and then failed every later tick. This drives the real CLI, the real
//! session, the real guard and a fake `gh` that logs each write.
#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Output};

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
mod common;

const HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";

/// `pr view` describes pull request 7 with `$AETHYME_FAKE_COMMENTS`; `label list`
/// answers the labels this fake has created; other reads answer empty; every
/// write is logged with its exact argv and succeeds.
const FAKE_GH: &str = r#"#!/bin/sh
case "$*" in
  "api --paginate repos/"*"/files?per_page=100 "*)
    if [ -n "$AETHYME_CHANGE_BARRIER" ]; then
      touch "$AETHYME_CHANGE_BARRIER/files-started"
      i=0
      while [ ! -f "$AETHYME_CHANGE_BARRIER/diff-started" ] && [ "$i" -lt 200 ]; do sleep 0.02; i=$((i + 1)); done
      [ -f "$AETHYME_CHANGE_BARRIER/diff-started" ] && touch "$AETHYME_CHANGE_BARRIER/files-overlapped"
    fi
    printf '[{"filename":"docs/a.md","previous_filename":null,"additions":3,"deletions":0}]\n'
    exit 0
    ;;
  *" --jq .author_association")
    printf 'MEMBER\n'
    exit 0
    ;;
esac
if [ "$1" = "api" ] && [ "$2" = "graphql" ] && [ "${4#query=query AethymeReviewSnapshot}" != "$4" ]; then
  printf '{"data":{"repository":{"pullRequest":{"headRefOid":"%s","baseRefName":"main","baseRef":{"name":"main","target":{"oid":"%s"}},"isDraft":%s,"state":"OPEN","isCrossRepository":%s,"reviews":{"totalCount":0}}}}}\n' "${AETHYME_SNAPSHOT_PR_HEAD-$AETHYME_FAKE_PR_HEAD}" "${AETHYME_LIVE_PR_BASE-$AETHYME_FAKE_PR_BASE}" "false" "false"
  exit 0
fi
if [ "$1" = "pr" ] && [ "$2" = "view" ]; then
  if [ -n "$AETHYME_READ_BARRIER" ] && [ "$7" = "labels,comments" ]; then
    touch "$AETHYME_READ_BARRIER/view-started"
    i=0
    while [ ! -f "$AETHYME_READ_BARRIER/labels-started" ] && [ "$i" -lt 200 ]; do sleep 0.02; i=$((i + 1)); done
    [ -f "$AETHYME_READ_BARRIER/labels-started" ] && touch "$AETHYME_READ_BARRIER/view-overlapped"
  fi
  case "$*" in
    *"--json headRefOid")
      printf '{"headRefOid":"%s"}\n' "$AETHYME_FAKE_PR_HEAD"
      exit 0
      ;;
  esac
  printf '{"number":7,"state":"OPEN","isDraft":false,"isCrossRepository":false,"authorAssociation":"MEMBER","baseRefName":"main","baseRefOid":"%s","headRefOid":"%s","changedFiles":1,"labels":[],"comments":%s,"commits":[],"files":[{"path":"docs/a.md","additions":3,"deletions":0}]}\n' "$AETHYME_FAKE_PR_BASE" "$AETHYME_FAKE_PR_HEAD" "${AETHYME_FAKE_COMMENTS:-[]}"
  exit 0
fi
if [ "$1" = "pr" ] && [ "$2" = "diff" ]; then
  if [ -n "$AETHYME_CHANGE_BARRIER" ]; then
    touch "$AETHYME_CHANGE_BARRIER/diff-started"
    i=0
    while [ ! -f "$AETHYME_CHANGE_BARRIER/files-started" ] && [ "$i" -lt 200 ]; do sleep 0.02; i=$((i + 1)); done
    [ -f "$AETHYME_CHANGE_BARRIER/files-started" ] && touch "$AETHYME_CHANGE_BARRIER/diff-overlapped"
  fi
  exit 0
fi
if [ "$1" = "label" ] && [ "$2" = "list" ]; then
  if [ -n "$AETHYME_READ_BARRIER" ]; then
    touch "$AETHYME_READ_BARRIER/labels-started"
    i=0
    while [ ! -f "$AETHYME_READ_BARRIER/view-started" ] && [ "$i" -lt 200 ]; do sleep 0.02; i=$((i + 1)); done
    [ -f "$AETHYME_READ_BARRIER/view-started" ] && touch "$AETHYME_READ_BARRIER/labels-overlapped"
  fi
  printf '['
  sep=''
  for name in $(cat "$AETHYME_FAKE_GH_LABELS" 2>/dev/null); do
    printf '%s{"name":"%s"}' "$sep" "$name"
    sep=','
  done
  printf ']\n'
  exit 0
fi
if [ "$1" = "label" ] && [ "$2" = "create" ]; then
  printf '%s\n' "$3" >> "$AETHYME_FAKE_GH_LABELS"
fi
if [ "$1" = "api" ]; then
  case "$*" in
    *"-X "*) ;;
    *) printf '[]\n'; exit 0 ;;
  esac
fi
printf '%s\n' "$*" >> "$AETHYME_FAKE_GH_LOG"
if [ "$1" = "pr" ] && [ "$2" = "comment" ]; then
  printf 'https://github.com/acme/product/pull/7#issuecomment-55\n'
fi
exit 0
"#;

struct Fixture {
    repo: tempfile::TempDir,
    state: tempfile::TempDir,
    bin: tempfile::TempDir,
    base: String,
    session: String,
}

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
    String::from_utf8(output.stdout).unwrap().trim().into()
}

impl Fixture {
    fn new() -> Self {
        Self::with_policy("[review.projection]\nenabled = true\n")
    }

    fn with_policy(policy: &str) -> Self {
        use std::os::unix::fs::PermissionsExt as _;

        let repo = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let gh = bin.path().join("gh");
        std::fs::write(&gh, FAKE_GH).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path = repo.path();
        git(path, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(path.join(".aethyme")).unwrap();
        std::fs::write(path.join(".aethyme/config.toml"), policy).unwrap();
        std::fs::write(path.join(".gitignore"), "/.aethyme/broker.db*\n").unwrap();
        std::fs::write(path.join("README.md"), "initial\n").unwrap();
        git(path, &["add", "-A"]);
        git(path, &["commit", "-qm", "initial"]);
        // The coordinated lane requires --repo to be this checkout's origin.
        git(
            path,
            &["remote", "add", "origin", "git@github.com:acme/product.git"],
        );
        let base = git(path, &["rev-parse", "main"]);

        let mut fixture = Self {
            repo,
            state,
            bin,
            base,
            session: String::new(),
        };
        let started = fixture.cli(
            &[
                "start",
                "--task",
                "project reviews",
                "--short-name",
                "project",
                "--json",
            ],
            &[],
        );
        assert!(
            started.status.success(),
            "start failed: {}",
            stderr(&started)
        );
        let value: serde_json::Value = serde_json::from_slice(&started.stdout).unwrap();
        let session = value.get("session").unwrap_or(&value);
        fixture.session = session["id"].as_i64().unwrap().to_string();
        fixture
    }

    fn log(&self) -> std::path::PathBuf {
        self.bin.path().join("gh.log")
    }

    fn cli(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut command = common::broker_cli(CLI, args);
        command
            .current_dir(self.repo.path())
            .env("AETHYME_HOST_STATE_DIR", self.state.path())
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.bin.path().display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("GIT_SSH_COMMAND", "false")
            .env_remove("GH_HOST")
            .env("AETHYME_AGENT_PID", std::process::id().to_string())
            .env("AETHYME_FAKE_GH_LOG", self.log())
            .env("AETHYME_FAKE_GH_LABELS", self.bin.path().join("labels"))
            .env("AETHYME_FAKE_PR_HEAD", HEAD)
            .env("AETHYME_FAKE_PR_BASE", &self.base);
        for (key, value) in env {
            command.env(key, value);
        }
        command.output().unwrap()
    }

    fn review_run(&self, comments: &str) -> Output {
        self.cli(
            &[
                "advanced",
                "review",
                "run",
                "--session",
                &self.session,
                "--repo",
                "acme/product",
                "--pr",
                "7",
                "--from-provider",
                "--json",
            ],
            &[("AETHYME_FAKE_COMMENTS", comments)],
        )
    }

    fn writes(&self) -> Vec<String> {
        std::fs::read_to_string(self.log())
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn review_fetches_pr_and_repository_labels_concurrently() {
    let fixture = Fixture::new();
    let barrier = fixture.bin.path().to_str().unwrap();
    let output = fixture.cli(
        &[
            "advanced",
            "review",
            "run",
            "--session",
            &fixture.session,
            "--repo",
            "acme/product",
            "--pr",
            "7",
            "--from-provider",
            "--json",
        ],
        &[("AETHYME_READ_BARRIER", barrier)],
    );
    assert!(
        output.status.success(),
        "review failed: {}\n{}",
        stderr(&output),
        String::from_utf8_lossy(&output.stdout)
    );
    for marker in ["view-overlapped", "labels-overlapped"] {
        assert!(
            fixture.bin.path().join(marker).exists(),
            "provider reads did not overlap: {marker}"
        );
    }
}

/// The file list and the diff describe one head, so both wait for the read that
/// names it. They do not depend on each other: the run overlaps them and
/// records each read's time.
#[test]
fn review_overlaps_the_file_list_with_the_diff() {
    let fixture = Fixture::new();
    let barrier = fixture.bin.path().to_str().unwrap();
    let output = fixture.cli(
        &[
            "advanced",
            "review",
            "run",
            "--session",
            &fixture.session,
            "--repo",
            "acme/product",
            "--pr",
            "7",
            "--from-provider",
            "--json",
        ],
        &[("AETHYME_CHANGE_BARRIER", barrier)],
    );
    assert!(
        output.status.success(),
        "review failed: {}\n{}",
        stderr(&output),
        String::from_utf8_lossy(&output.stdout)
    );
    for marker in ["files-overlapped", "diff-overlapped"] {
        assert!(
            fixture.bin.path().join(marker).exists(),
            "provider reads did not overlap: {marker}"
        );
    }
    let metrics = std::fs::read_to_string(
        fixture
            .repo
            .path()
            .join(".aethyme/logs/command-metrics.jsonl"),
    )
    .expect("review run writes command metrics");
    let phases = metrics
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|metric| {
            // A span under a millisecond keeps only its count.
            let ran = |name: &str| {
                metric["phase_timings_ms"].get(name).is_some()
                    || metric["phase_counts"].get(name).is_some()
            };
            ran("review_run_change_read").then(|| {
                let mut phases = metric["phase_timings_ms"].clone();
                for name in metric["phase_counts"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(n, _)| n)
                {
                    if phases.get(name).is_none() {
                        phases[name] = serde_json::json!(0);
                    }
                }
                phases
            })
        })
        .expect("a review run metric with its phases");
    for phase in [
        "review_run_change_read",
        "review_run_snapshot_read",
        "review_run_pr_facts_read",
        "review_run_files_read",
        "review_run_diff_read",
        "review_run_prefetch_wait",
        "review_run_classify",
    ] {
        assert!(
            phases[phase].as_u64().is_some(),
            "missing {phase}: {phases}"
        );
    }
}

#[test]
fn every_projection_write_runs_through_the_ref_guard_without_acknowledgement() {
    let fixture = Fixture::new();

    // First tick: no Aethyme comment and no labels exist yet.
    let first = fixture.review_run("[]");
    assert!(
        first.status.success(),
        "first tick failed: {}\n{}",
        stderr(&first),
        String::from_utf8_lossy(&first.stdout)
    );
    let writes = fixture.writes();
    assert!(
        writes.iter().any(|w| w.starts_with("pr comment 7 --body")),
        "comment not created: {writes:?}"
    );
    assert!(
        writes
            .iter()
            .any(|w| w.starts_with("label create aethyme/size:trivial")),
        "label not created: {writes:?}"
    );
    assert!(
        writes
            .iter()
            .any(|w| w.starts_with("pr edit 7 --add-label") && w.contains("aethyme/size:trivial")),
        "labels not added: {writes:?}"
    );

    // Second tick: the Aethyme comment exists with stale content, so it is
    // edited in place through the allowlisted API form.
    std::fs::remove_file(fixture.log()).unwrap();
    let stale = serde_json::json!([{
        "body": "<!-- aethyme:review -->\nstale\n",
        "url": "https://github.com/acme/product/pull/7#issuecomment-55",
        "author": {"login": "aethyme-bot"}
    }])
    .to_string();
    let second = fixture.review_run(&stale);
    assert!(
        second.status.success(),
        "second tick failed: {}\n{}",
        stderr(&second),
        String::from_utf8_lossy(&second.stdout)
    );
    let writes = fixture.writes();
    assert!(
        writes
            .iter()
            .any(|w| w.starts_with("api -X PATCH repos/acme/product/issues/comments/55 -f body=")),
        "comment not edited in place: {writes:?}"
    );
    assert!(
        !writes.iter().any(|w| w.starts_with("pr comment")),
        "a second comment was created: {writes:?}"
    );
}

#[test]
fn provider_review_records_live_target_or_leaves_base_unproven() {
    const POLICY: &str = r#"
[review.trigger]
enabled = true
[review.trigger.default_schedule]
freshness = "head_and_base"
[[review.trigger.rule]]
name = "always-code-review"
require = ["code"]
[review.routing]
enabled = true
[review.routing.default_route]
backend = "record"
"#;
    const LIVE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const OTHER_HEAD: &str = "dddddddddddddddddddddddddddddddddddddddd";
    for (provider_base, snapshot_head, expected) in [
        (LIVE, HEAD, Some(LIVE)),
        ("", HEAD, None),
        ("bad-oid", HEAD, None),
        (LIVE, OTHER_HEAD, None),
    ] {
        let fixture = Fixture::with_policy(POLICY);
        assert_ne!(fixture.base, LIVE);
        let run = fixture.cli(
            &[
                "advanced",
                "review",
                "run",
                "--session",
                &fixture.session,
                "--repo",
                "acme/product",
                "--pr",
                "7",
                "--from-provider",
                "--base",
                "main",
                "--json",
            ],
            &[
                ("AETHYME_LIVE_PR_BASE", provider_base),
                ("AETHYME_SNAPSHOT_PR_HEAD", snapshot_head),
            ],
        );
        assert!(
            run.status.success(),
            "{}\n{}",
            stderr(&run),
            String::from_utf8_lossy(&run.stdout)
        );
        let ledger = fixture.cli(
            &[
                "advanced",
                "review",
                "ledger",
                "--repo",
                "acme/product",
                "--pr",
                "7",
                "--json",
            ],
            &[],
        );
        assert!(ledger.status.success(), "{}", stderr(&ledger));
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&ledger.stdout).unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["head_commit"], HEAD);
        assert_eq!(rows[0]["base_commit"].as_str(), expected);
    }
}
