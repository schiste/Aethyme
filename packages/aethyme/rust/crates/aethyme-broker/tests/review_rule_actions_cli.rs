//! #584 part B: rules act on the measured classification -- a mention for a
//! large change, an automatic waiver bound to the head for a trivial one.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
mod common;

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

const WAIVE_TRIVIAL: &str = r#"
[review.trigger]
enabled = true

[[review.trigger.rule]]
name = "trivial-code"
waive = ["code"]
max_tier = "trivial"

[[review.trigger.rule]]
name = "large-code"
require = ["code"]
min_tier = "large"
"#;

struct Fixture {
    root: tempfile::TempDir,
    fake_bin: PathBuf,
    base: String,
    env: Vec<(String, String)>,
}

impl Fixture {
    /// A repository whose `main` carries `policy`, and a fake `gh` that
    /// describes pull request 7 from `$FAKE_PR_FILES` at `$FAKE_PR_HEAD`.
    fn new(policy: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        git(path, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(path.join(".aethyme")).unwrap();
        std::fs::write(path.join(".aethyme/config.toml"), policy).unwrap();
        std::fs::write(
            path.join(".gitignore"),
            "/.aethyme/broker.db*\n/host-state/\n/fake-bin/\n",
        )
        .unwrap();
        std::fs::write(path.join("README.md"), "initial\n").unwrap();
        git(path, &["add", "-A"]);
        git(path, &["commit", "-qm", "initial"]);
        git(
            path,
            &["remote", "add", "origin", "git@github.com:acme/product.git"],
        );
        let fake_bin = path.join("fake-bin");
        std::fs::create_dir(&fake_bin).unwrap();
        let gh = fake_bin.join("gh");
        std::fs::write(
            &gh,
            r#"#!/bin/sh
case "$*" in
  "api --paginate repos/"*"/files?per_page=100 "*)
    printf '%s\n' "$FAKE_PR_FILES" | sed 's/"path"/"filename"/g'
    exit 0
    ;;
  *" --jq .author_association")
    printf 'MEMBER\n'
    exit 0
    ;;
esac
if [ "$1" = "api" ] && [ "$2" = "graphql" ] && [ "${4#query=query AethymeReviewSnapshot}" != "$4" ]; then
  printf '{"data":{"repository":{"pullRequest":{"headRefOid":"%s","baseRefName":"main","baseRef":{"name":"main","target":{"oid":"%s"}},"isDraft":%s,"state":"OPEN","isCrossRepository":%s,"reviews":{"totalCount":0}}}}}\n' "$FAKE_PR_HEAD" "$FAKE_PR_BASE" "false" "false"
  exit 0
fi
if [ "$1" = "pr" ] && [ "$2" = "view" ]; then
  case "$*" in
    *"--json headRefOid")
      # The re-read right before a waiver is written.
      printf '{"headRefOid":"%s"}\n' "${FAKE_PR_HEAD_RECHECK:-$FAKE_PR_HEAD}"
      exit 0
      ;;
  esac
  printf '{"number":7,"state":"OPEN","isDraft":false,"isCrossRepository":false,"authorAssociation":"MEMBER","baseRefName":"main","baseRefOid":"%s","headRefOid":"%s","changedFiles":%s,"labels":[],"comments":[],"commits":[],"files":%s}\n' "$FAKE_PR_BASE" "$FAKE_PR_HEAD" "${FAKE_PR_COUNT:-1}" "$FAKE_PR_FILES"
  exit 0
fi
if [ "$1" = "pr" ] && [ "$2" = "diff" ]; then
  exit 0
fi
if [ "$1" = "api" ]; then
  printf '[]\n'
  exit 0
fi
echo "unexpected gh $*" >&2
exit 1
"#,
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&gh).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&gh, permissions).unwrap();
        let base = git(path, &["rev-parse", "main"]);
        Self {
            root,
            fake_bin,
            base,
            env: Vec::new(),
        }
    }

    fn broker(&self, args: &[&str], head: &str, files: &str) -> serde_json::Value {
        let path = format!(
            "{}:{}",
            self.fake_bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let output = common::broker_cli(CLI, args)
            .current_dir(self.root.path())
            .env("PATH", path)
            .env(
                "AETHYME_HOST_STATE_DIR",
                self.root.path().join("host-state"),
            )
            .env("AETHYME_AGENT_PID", std::process::id().to_string())
            .env("FAKE_PR_HEAD", head)
            .env("FAKE_PR_FILES", files)
            .env("FAKE_PR_BASE", &self.base)
            .envs(self.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?} failed: {}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        serde_json::from_slice(&output.stdout).unwrap_or(serde_json::Value::Null)
    }

    fn run(&self, head: &str, files: &str) {
        self.broker(
            &[
                "advanced",
                "review",
                "run",
                "--session",
                "1",
                "--repo",
                "acme/product",
                "--pr",
                "7",
                "--from-provider",
                "--json",
            ],
            head,
            files,
        );
    }

    fn ledger(&self) -> Vec<serde_json::Value> {
        let value = self.broker(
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
            "",
            "[]",
        );
        value
            .as_array()
            .cloned()
            .or_else(|| value["requests"].as_array().cloned())
            .unwrap_or_default()
    }
}

const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TRIVIAL: &str = r#"[{"path":"docs/a.md","additions":3,"deletions":0}]"#;
const LARGE: &str = r#"[{"path":"src/lib.rs","additions":2000,"deletions":0}]"#;
const TRIVIAL_WORKFLOW: &str =
    r#"[{"path":".github/workflows/ci.yml","additions":1,"deletions":0}]"#;

fn waivers(ledger: &[serde_json::Value]) -> Vec<(String, String)> {
    ledger
        .iter()
        .filter(|row| row["state"] == "waived")
        .map(|row| {
            (
                row["review_type"].as_str().unwrap().to_string(),
                row["head_commit"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn a_trivial_change_is_auto_waived_at_its_head_and_a_new_head_is_not() {
    let fixture = Fixture::new(WAIVE_TRIVIAL);
    fixture.run(HEAD_A, TRIVIAL);
    let ledger = fixture.ledger();
    assert_eq!(
        waivers(&ledger),
        vec![("code".to_string(), HEAD_A.to_string())],
        "{ledger:#?}"
    );
    let row = ledger.iter().find(|row| row["state"] == "waived").unwrap();
    let detail = row["detail"].as_str().unwrap();
    assert!(
        detail.contains("aethyme review rule `trivial-code`"),
        "{detail}"
    );
    assert!(
        detail.contains("trivial change, 1 files, 3 changed lines"),
        "{detail}"
    );

    // The next head is large: the waiver stays bound to HEAD_A, and nothing
    // waives HEAD_B.
    fixture.run(HEAD_B, LARGE);
    assert_eq!(
        waivers(&fixture.ledger()),
        vec![("code".to_string(), HEAD_A.to_string())]
    );

    // Re-running the same head writes nothing new.
    fixture.run(HEAD_A, TRIVIAL);
    assert_eq!(waivers(&fixture.ledger()).len(), 1);
}

#[test]
fn a_guarded_signal_keeps_the_review_even_when_the_rule_matches() {
    let fixture = Fixture::new(WAIVE_TRIVIAL);
    fixture.run(HEAD_A, TRIVIAL_WORKFLOW);
    assert!(waivers(&fixture.ledger()).is_empty());
}

#[test]
fn plan_shows_the_mention_for_a_large_change_only_and_never_promises_a_waiver() {
    let policy = format!(
        "{WAIVE_TRIVIAL}\n[review.routing]\nenabled = true\n\n\
         [review.routing.route.code]\nbackend = \"provider_comment\"\nmention = \"codex\"\n\n\
         [review.projection]\nenabled = true\n"
    );
    let fixture = Fixture::new(&policy);
    let root = fixture.root.path();
    git(root, &["checkout", "-q", "-b", "change"]);
    std::fs::write(root.join("docs.md"), "one\ntwo\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "trivial"]);
    let plan_args = [
        "advanced",
        "review",
        "plan",
        "--base",
        "main",
        "--pr",
        "7",
        "--repo",
        "acme/product",
    ];
    let plan = fixture.broker(&plan_args, "", "[]");
    assert_eq!(plan["change"]["tier"], "trivial");
    assert_eq!(plan["dispatch"], serde_json::json!([]), "{plan:#}");
    // The plan is offline: fork and first-time status are not read, so it
    // shows the waiver refused rather than promising one.
    assert!(
        plan["rule_actions"]["waivers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let refused = &plan["rule_actions"]["refused_waivers"][0];
    assert_eq!(refused["review_type"], "code");
    assert!(
        refused["why"].as_str().unwrap().contains("from_fork"),
        "{refused}"
    );

    let lines: String = (0..1000).map(|line| format!("line {line}\n")).collect();
    std::fs::write(root.join("big.rs"), lines).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "large"]);
    let plan = fixture.broker(&plan_args, "", "[]");
    assert_eq!(plan["change"]["tier"], "large");
    assert!(
        plan["rule_actions"]["waivers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let dispatch = plan["dispatch"].to_string();
    assert!(dispatch.contains("@codex"), "{dispatch}");
}

#[test]
fn a_head_that_moves_between_classification_and_write_gets_no_waiver() {
    let mut fixture = Fixture::new(WAIVE_TRIVIAL);
    fixture
        .env
        .push(("FAKE_PR_HEAD_RECHECK".into(), HEAD_B.into()));
    fixture.run(HEAD_A, TRIVIAL);
    assert!(waivers(&fixture.ledger()).is_empty());
}

#[test]
fn rules_in_a_disabled_trigger_never_waive() {
    let fixture = Fixture::new(&WAIVE_TRIVIAL.replace("enabled = true", "enabled = false"));
    fixture.run(HEAD_A, TRIVIAL);
    assert!(waivers(&fixture.ledger()).is_empty());
}

#[test]
fn a_truncated_file_list_gets_no_waiver() {
    let mut fixture = Fixture::new(WAIVE_TRIVIAL);
    // The provider says 150 files changed but listed one.
    fixture.env.push(("FAKE_PR_COUNT".into(), "150".into()));
    fixture.run(HEAD_A, TRIVIAL);
    assert!(waivers(&fixture.ledger()).is_empty());
}
