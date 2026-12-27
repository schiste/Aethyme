//! What `review run` decides when the provider answered in part or not at all,
//! or answered about two heads: nothing is waived, dropped or treated as ours
//! on it, and the run that reads the answer decides.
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

    fn asked_for_security(&self) -> bool {
        self.ledger().iter().any(|(kind, ..)| kind == "security")
    }

    /// Which review types the local change needs, from `review plan`.
    fn planned(&self) -> Vec<String> {
        let args = ["advanced", "review", "plan", "--base", "main", "--pr", "7"];
        json(&self.cli(&args, &[]))["eligible"]
            .as_array()
            .unwrap()
            .iter()
            .map(|review| review["review_type"].as_str().unwrap().to_string())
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

/// An answer without the fork status is not "ours": the review waits. The
/// opening it was asked for on is still an opening for the run that reads it.
#[test]
fn a_review_waits_for_an_unread_fork_status_and_the_next_run_asks_for_it() {
    let fixture = Fixture::new(&security_when("on = [\"pull_request_opened\"]"));
    fixture.run(&[("FAKE_FORK", "null")]);
    assert_eq!(
        fixture.ledger(),
        Vec::<Row>::new(),
        "reviewed as if it were ours"
    );

    fixture.run(&[]);
    assert!(
        fixture.asked_for_security(),
        "the opening was used up while the fork status was unread"
    );
}

#[test]
fn an_unread_author_gets_the_review_a_new_contributor_gets() {
    let fixture = Fixture::new(&security_when("first_time_contributor = true"));
    fixture.run(&[("FAKE_ASSOCIATION_FAIL", "1")]);
    assert!(
        fixture.asked_for_security(),
        "treated as an established author"
    );
}

#[test]
fn a_member_does_not_get_the_review_a_new_contributor_gets() {
    let fixture = Fixture::new(&security_when("first_time_contributor = true"));
    fixture.run(&[]);
    assert_eq!(fixture.ledger(), Vec::<Row>::new());
}

/// Not knowing whether a rule matches neither adds its label nor removes the
/// one a run that knew put there.
#[test]
fn an_unread_author_leaves_a_rule_label_as_it_is() {
    let fixture = Fixture::new(
        "[review.trigger]\nenabled = true\n\n[[review.trigger.rule]]\nname = \"newcomer\"\n\
         labels = [\"newcomer\"]\nfirst_time_contributor = true\n\n\
         [review.projection]\nenabled = true\n",
    );
    let carried = ("FAKE_LABELS", r#"[{"name":"aethyme/newcomer"}]"#);
    let touched = |env: &[(&str, &str)]| {
        json(&fixture.review(&["--dry-run"], env))
            .to_string()
            .contains("aethyme/newcomer")
    };
    assert!(touched(&[("FAKE_ASSOCIATION", "NONE")]), "control: added");
    assert!(touched(&[carried]), "control: removed for a member");
    assert!(
        !touched(&[carried, ("FAKE_ASSOCIATION_FAIL", "1")]),
        "removed on an unread author"
    );
    assert!(
        !touched(&[("FAKE_ASSOCIATION_FAIL", "1")]),
        "added on an unread author"
    );
}

/// The provider says more files changed than it listed: the one a path rule
/// watches may be among the rest.
#[test]
fn a_short_file_list_does_not_clear_a_path_rule() {
    let fixture = Fixture::new(&security_when("paths = [\"src/auth/**\"]"));
    fixture.run(&[("FAKE_PR_COUNT", "3001")]);
    assert!(fixture.asked_for_security(), "cleared on a partial list");
}

/// Files past the first page are read, so the rule matches what changed and a
/// long pull request that leaves the path alone is not reviewed for its length.
#[test]
fn every_page_of_the_file_list_is_read() {
    let policy = security_when("paths = [\"src/auth/**\"]");
    let watched =
        format!("{DOCS}\n[{{\"filename\":\"src/auth/login.rs\",\"additions\":1,\"deletions\":0}}]");
    let fixture = Fixture::new(&policy);
    fixture.run(&[("FAKE_PR_COUNT", "2"), ("FAKE_PR_FILES", &watched)]);
    assert!(fixture.asked_for_security(), "the second page was not read");

    let fixture = Fixture::new(&policy);
    let unwatched = watched.replace("src/auth/", "src/ui/");
    fixture.run(&[("FAKE_PR_COUNT", "2"), ("FAKE_PR_FILES", &unwatched)]);
    assert_eq!(fixture.ledger(), Vec::<Row>::new());
}

/// A failed list is not an empty one: nothing is decided, and the same command
/// works once the provider answers.
#[test]
fn an_unreadable_file_list_decides_nothing() {
    let fixture = Fixture::new(&security_when("paths = [\"docs/**\"]"));
    let output = fixture.review(&[], &[("FAKE_FILES_FAIL", "1")]);
    assert!(!output.status.success(), "decided without a file list");
    // `--json` reports the error on stdout.
    let error = String::from_utf8_lossy(&output.stdout);
    assert!(error.contains("run it again"), "{error}");
    assert_eq!(fixture.ledger(), Vec::<Row>::new());

    fixture.run(&[]);
    assert!(fixture.asked_for_security());
}

#[test]
fn a_file_moved_out_of_a_watched_path_still_matches_its_rule() {
    let fixture = Fixture::new(&security_when("paths = [\"src/auth/**\"]"));
    let moved = r#"[{"filename":"lib/login.rs","previous_filename":"src/auth/login.rs","additions":0,"deletions":0}]"#;
    fixture.run(&[("FAKE_PR_FILES", moved)]);
    assert!(fixture.asked_for_security(), "only the new path was seen");
}

#[test]
fn a_local_move_out_of_a_watched_path_still_matches_its_rule() {
    let fixture = Fixture::new(&security_when("paths = [\"src/auth/**\"]"));
    let repo = fixture.repo.path();
    git(repo, &["checkout", "-q", "-b", "change"]);
    std::fs::create_dir_all(repo.join("lib")).unwrap();
    git(repo, &["mv", "src/auth/login.rs", "lib/login.rs"]);
    git(repo, &["commit", "-qm", "refactor: move"]);
    assert_eq!(fixture.planned(), ["security"]);
}

#[test]
fn a_local_path_git_would_quote_still_matches_its_rule() {
    let fixture = Fixture::new(&security_when("paths = [\"src/auth/**\"]"));
    let repo = fixture.repo.path();
    git(repo, &["checkout", "-q", "-b", "change"]);
    std::fs::write(repo.join("src/auth/mot clé.rs"), "two\n").unwrap();
    git(repo, &["commit", "-qam", "fix: edit"]);
    assert_eq!(fixture.planned(), ["security"]);
}

const WAIVE_TRIVIAL: &str = "[review.trigger]\nenabled = true\n\n[[review.trigger.rule]]\n\
     name = \"trivial-code\"\nwaive = [\"code\"]\nmax_tier = \"trivial\"\n";

/// A push lands while the diff is read, so the diff and the recorded head are
/// two different commits. Neither is waived; the next run, on a head that holds
/// still, is.
#[test]
fn a_diff_taken_from_another_head_waives_nothing() {
    let fixture = Fixture::new(WAIVE_TRIVIAL);
    fixture.run(&[("FAKE_MOVE_TO", HEAD_B)]);
    assert!(
        fixture.state_file("moved").exists(),
        "the push never landed"
    );
    assert_eq!(
        fixture.ledger(),
        Vec::<Row>::new(),
        "waived on another head's diff"
    );

    fixture.run(&[("FAKE_MOVE_TO", HEAD_B)]);
    let waived: Row = ("code".into(), "waived".into(), HEAD_B.into());
    assert_eq!(fixture.ledger(), vec![waived]);
}

/// The pull request everything was read about is decided as before, for one
/// more provider call: the file list.
#[test]
fn a_fully_read_pull_request_costs_one_more_call_and_is_waived_as_before() {
    let fixture = Fixture::new(WAIVE_TRIVIAL);
    fixture.run(&[]);
    let waived: Row = ("code".into(), "waived".into(), HEAD_A.into());
    assert_eq!(fixture.ledger(), vec![waived]);
    let calls = std::fs::read_to_string(fixture.state_file("calls")).unwrap();
    let count = |prefix: &str| calls.lines().filter(|c| c.starts_with(prefix)).count();
    assert_eq!(count("api --paginate"), 1, "{calls}");
    // The change, the labels and comments, and the head again for the waiver.
    assert_eq!(count("pr view"), 3, "{calls}");
    assert_eq!(calls.lines().count(), 9, "{calls}");
}
