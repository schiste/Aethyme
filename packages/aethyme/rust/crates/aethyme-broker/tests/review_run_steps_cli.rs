//! What `review run` refuses, what it expires, and a run that reads the
//! change from the local checkout.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
mod common;

/// Describes pull request 7. `$FAKE_PR_FILES` is what the files endpoint
/// prints, one JSON array per page; `pr view --json files` knows only the first
/// page and no rename source, as `gh` does. `$FAKE_MOVE_TO` is a push that lands
/// while the diff is read. Every call is logged to `$STATE/calls`.
const FAKE_GH: &str = r#"#!/bin/sh
STATE="$FAKE_STATE"
printf '%s\n' "$*" | head -n 1 >> "$STATE/calls"
head="$FAKE_PR_HEAD"
case "$*" in
  "pr view "*"headRefOid,baseRefOid"*)
    if [ -n "$FAKE_MOVE_TO" ]; then
      # Wide enough that a diff read started beside this one always wins.
      i=0
      while [ ! -f "$STATE/moved" ] && [ "$i" -lt 100 ]; do sleep 0.02; i=$((i + 1)); done
    fi
    ;;
esac
[ -n "$FAKE_MOVE_TO" ] && [ -f "$STATE/moved" ] && head="$FAKE_MOVE_TO"
case "$*" in
  "api graphql "*)
    [ -n "$FAKE_SNAPSHOT_FAIL" ] && exit 1
    printf '{"data":{"repository":{"pullRequest":{"headRefOid":"%s","baseRefName":"main","baseRef":{"name":"main","target":{"oid":"%s"}},"isDraft":false,"state":"OPEN","isCrossRepository":%s,"reviews":{"totalCount":0}}}}}\n' "$head" "$FAKE_PR_BASE" "${FAKE_FORK:-false}"
    ;;
  "api --paginate repos/acme/product/pulls/7/files?per_page=100 "*)
    [ -n "$FAKE_FILES_FAIL" ] && exit 1
    printf '%s\n' "$FAKE_PR_FILES"
    ;;
  *" --jq .author_association")
    [ -n "$FAKE_ASSOCIATION_FAIL" ] && exit 1
    printf '%s\n' "${FAKE_ASSOCIATION:-MEMBER}"
    ;;
  "api user "*) printf 'aethyme-bot\n' ;;
  # The repository has at least the labels the pull request carries.
  "label list "*) printf '%s\n' "${FAKE_LABELS:-[]}" ;;
  "pr view "*"--json headRefOid") printf '{"headRefOid":"%s"}\n' "$head" ;;
  "pr view "*)
    printf '{"baseRefOid":"%s","headRefOid":"%s","changedFiles":%s,"labels":%s,"comments":[],"commits":[],"files":%s}\n' \
      "$FAKE_PR_BASE" "$head" "${FAKE_PR_COUNT:-1}" "${FAKE_LABELS:-[]}" \
      "$(printf '%s\n' "$FAKE_PR_FILES" | head -n 1 | sed 's/"filename"/"path"/g')"
    ;;
  "pr diff "*) touch "$STATE/moved" ;;
  *) echo "unexpected gh $*" >&2; exit 1 ;;
esac
"#;

const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const DOCS: &str = r#"[{"filename":"docs/a.md","additions":3,"deletions":0}]"#;

/// One rule asking for a `security` review under `condition`.
fn security_when(condition: &str) -> String {
    format!(
        "[review.trigger]\nenabled = true\n\n[[review.trigger.rule]]\nname = \"watched\"\n\
         require = [\"security\"]\n{condition}\n\n[review.routing]\nenabled = true\n\n\
         [review.routing.default_route]\nbackend = \"record\"\n"
    )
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

/// `(review type, state, head)` of one ledger row.
type Row = (String, String, String);

struct Fixture {
    repo: tempfile::TempDir,
    state: tempfile::TempDir,
    bin: tempfile::TempDir,
    base: String,
    session: String,
}

impl Fixture {
    fn new(policy: &str) -> Self {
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
        std::fs::create_dir_all(path.join("src/auth")).unwrap();
        std::fs::write(path.join("src/auth/login.rs"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(path.join("src/auth/mot clé.rs"), "one\n").unwrap();
        git(path, &["add", "-A"]);
        git(path, &["commit", "-qm", "initial"]);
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
        let start = [
            "start",
            "--task",
            "route reviews",
            "--short-name",
            "router",
            "--json",
        ];
        let started = json(&fixture.cli(&start, &[]));
        fixture.session = started["id"].as_i64().expect("a session id").to_string();
        // Count only what the review itself asks the provider.
        let _ = std::fs::remove_file(fixture.state_file("calls"));
        fixture
    }

    fn cli(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        common::broker_cli(CLI, args)
            .current_dir(self.repo.path())
            .env("AETHYME_HOST_STATE_DIR", self.state.path().join("host"))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.bin.path().display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("AETHYME_AGENT_PID", std::process::id().to_string())
            .env("FAKE_STATE", self.state.path())
            .env("FAKE_PR_HEAD", HEAD_A)
            .env("FAKE_PR_BASE", &self.base)
            .env("FAKE_PR_FILES", DOCS)
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    fn review(&self, extra: &[&str], env: &[(&str, &str)]) -> Output {
        let mut args = vec![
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
        ];
        args.extend_from_slice(extra);
        self.cli(&args, env)
    }

    fn run(&self, env: &[(&str, &str)]) -> serde_json::Value {
        json(&self.review(&[], env))
    }

    fn ledger(&self) -> Vec<Row> {
        let args = [
            "advanced",
            "review",
            "ledger",
            "--repo",
            "acme/product",
            "--pr",
            "7",
            "--json",
        ];
        let text = |row: &serde_json::Value, key: &str| row[key].as_str().unwrap().to_string();
        json(&self.cli(&args, &[]))
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    text(row, "review_type"),
                    text(row, "state"),
                    text(row, "head_commit"),
                )
            })
            .collect()
    }

    fn state_file(&self, name: &str) -> PathBuf {
        self.state.path().join(name)
    }
}

fn json(output: &Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

const WAIVE_TRIVIAL: &str = "[review.trigger]\nenabled = true\n\n[[review.trigger.rule]]\n\
     name = \"trivial-code\"\nwaive = [\"code\"]\nmax_tier = \"trivial\"\n";

fn message(output: &Output) -> String {
    assert!(!output.status.success(), "{output:?}");
    // `--json` reports the error on stdout.
    let error: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    error["error"]["message"].as_str().unwrap().to_string()
}

#[test]
fn a_missing_session_is_reported_before_the_repository_and_the_pull_request() {
    let fixture = Fixture::new(WAIVE_TRIVIAL);
    let refusal = |extra: &[&str]| {
        let mut args = vec!["advanced", "review", "run", "--json"];
        args.extend_from_slice(extra);
        message(&fixture.cli(&args, &[]))
    };
    assert_eq!(refusal(&[]), "review run requires --session <id>");
    assert_eq!(
        refusal(&["--dry-run"]),
        "review run requires --repo <owner/name>"
    );
    assert_eq!(
        refusal(&["--session", &fixture.session]),
        "review run requires --repo <owner/name>"
    );
    assert_eq!(
        refusal(&["--dry-run", "--repo", "acme/product"]),
        "review run requires --pr <number>"
    );
}

#[test]
fn a_head_that_is_not_the_expected_one_records_nothing() {
    let fixture = Fixture::new(&security_when("paths = [\"docs/**\"]"));
    let output = fixture.review(&["--head", HEAD_B], &[]);
    assert_eq!(
        message(&output),
        format!(
            "pull request 7 is at {HEAD_A}, not the expected head {HEAD_B}; review was not run"
        )
    );
    assert_eq!(fixture.ledger(), Vec::<Row>::new());
}

/// A dry run says which rows it would stop waiting for and leaves them; the
/// real run abandons them.
#[test]
fn a_stale_request_is_named_by_a_dry_run_and_abandoned_by_a_real_one() {
    let policy = format!(
        "{}stale_after_minutes = 1\n",
        security_when("paths = [\"docs/**\"]")
    );
    let fixture = Fixture::new(&policy);
    fixture.run(&[]);
    let before = fixture.ledger();
    assert_eq!(before.len(), 1, "{before:?}");
    assert_ne!(before[0].1, "abandoned");
    rusqlite::Connection::open(fixture.repo.path().join(".aethyme/broker.db"))
        .unwrap()
        .execute("UPDATE review_requests SET updated_at = 1", [])
        .unwrap();

    let moved = [("FAKE_PR_HEAD", HEAD_B)];
    let dry = json(&fixture.review(&["--dry-run"], &moved));
    assert_eq!(dry["performed"], false);
    let expired = dry["expired"].as_array().unwrap();
    assert_eq!(expired.len(), 1, "{dry}");
    assert_eq!(
        expired[0]["why"],
        format!(
            "no report in 1 minutes while {}; the router stopped waiting",
            before[0].1
        )
    );
    assert_eq!(fixture.ledger(), before, "a dry run wrote");

    let real = fixture.run(&moved);
    assert_eq!(real["expired"], dry["expired"]);
    let after = fixture.ledger();
    assert!(
        after.contains(&("security".into(), "abandoned".into(), HEAD_A.into())),
        "{after:?}"
    );
}

/// Without `--from-provider` the change, the head a waiver binds to and the
/// base come from the checkout the command runs in.
#[test]
fn a_local_run_waives_and_records_at_the_checkouts_head_and_base() {
    let policy = format!(
        "{WAIVE_TRIVIAL}\n[[review.trigger.rule]]\nname = \"docs\"\nrequire = [\"security\"]\n\
         paths = [\"docs/**\"]\n\n[review.routing]\nenabled = true\n\n\
         [review.routing.default_route]\nbackend = \"record\"\n"
    );
    let fixture = Fixture::new(&policy);
    let repo = fixture.repo.path();
    git(repo, &["checkout", "-q", "-b", "change"]);
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(repo.join("docs/a.md"), "words\n").unwrap();
    git(repo, &["add", "docs"]);
    git(repo, &["commit", "-qm", "docs: words"]);
    let head = git(repo, &["rev-parse", "HEAD"]);
    let args = [
        "advanced",
        "review",
        "run",
        "--session",
        &fixture.session,
        "--repo",
        "acme/product",
        "--pr",
        "7",
        "--base",
        "main",
        "--json",
    ];
    let report = json(&fixture.cli(&args, &[("FAKE_SNAPSHOT_FAIL", "1")]));
    assert_eq!(report["head"], head.as_str());
    assert_eq!(report["base"], "main");
    assert_eq!(report["performed"], true);
    let mut rows = fixture.ledger();
    rows.sort();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0], ("code".into(), "waived".into(), head.clone()));
    assert_eq!(rows[1].0, "security");
    assert_eq!(rows[1].2, head);
    let bound: Option<String> = rusqlite::Connection::open(repo.join(".aethyme/broker.db"))
        .unwrap()
        .query_row(
            "SELECT base_commit FROM review_requests WHERE review_type = 'security'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(bound.as_deref(), Some(fixture.base.as_str()));

    // The waiver already written at this head is not written again.
    json(&fixture.cli(&args, &[("FAKE_SNAPSHOT_FAIL", "1")]));
    assert_eq!(fixture.ledger().len(), 2);
}
