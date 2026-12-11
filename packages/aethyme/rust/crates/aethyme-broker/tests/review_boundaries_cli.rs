//! `[review.boundaries]`: `review plan` reports the measured finding, and
//! `review boundary-check` turns it into an exit code.

use std::path::Path;
use std::process::{Command, Output};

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

const BOUNDARIES: &str = "[review.projection]\nenabled = true\n\
    [review.boundaries]\nlevel = \"error\"\n\
    groups = { backend = [\"backend/**\"], frontend = [\"frontend/**\"], docs = [\"docs/**\"] }\n\
    shared = [\"contracts/**\"]\nallow = [[\"backend\", \"docs\"]]\n\
    exempt_labels = [\"aethyme/boundary-exempt\"]\n";

/// `policy` committed on `main`; a `change` branch writing `files` with `message`.
fn repository(policy: &str, files: &[&str], message: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    git(path, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(path.join(".aethyme")).unwrap();
    std::fs::write(path.join(".aethyme/config.toml"), policy).unwrap();
    std::fs::write(
        path.join(".gitignore"),
        "/.aethyme/broker.db*\n/host-state/\n",
    )
    .unwrap();
    std::fs::write(path.join("README.md"), "initial\n").unwrap();
    git(path, &["add", "-A"]);
    git(path, &["commit", "-qm", "initial"]);
    git(path, &["checkout", "-q", "-b", "change"]);
    for file in files {
        let target = path.join(file);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, "x\n").unwrap();
    }
    git(path, &["add", "-A"]);
    git(path, &["commit", "-qm", message]);
    root
}

fn run(root: &Path, args: &[&str]) -> Output {
    common::broker_cli(CLI, args)
        .current_dir(root)
        .env("AETHYME_HOST_STATE_DIR", root.join("host-state"))
        .env("AETHYME_AGENT_PID", std::process::id().to_string())
        .output()
        .unwrap()
}

fn plan(root: &Path) -> serde_json::Value {
    let output = run(
        root,
        &["advanced", "review", "plan", "--base", "main", "--pr", "7"],
    );
    assert!(
        output.status.success(),
        "review plan failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn check(root: &Path, extra: &[&str]) -> Output {
    let mut args = vec![
        "advanced",
        "review",
        "boundary-check",
        "--base",
        "main",
        "--json",
    ];
    args.extend_from_slice(extra);
    run(root, &args)
}

fn added_labels(plan: &serde_json::Value) -> Vec<String> {
    plan["projection"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|action| action["action"] == "add_labels")
        .flat_map(|action| action["names"].as_array().unwrap().clone())
        .map(|name| name.as_str().unwrap().to_string())
        .collect()
}

fn comment_body(plan: &serde_json::Value) -> String {
    plan["projection"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["action"] == "create_comment")
        .map(|action| action["body"].as_str().unwrap().to_string())
        .unwrap_or_default()
}

#[test]
fn plan_reports_a_crossing_labels_it_and_names_it_in_the_comment() {
    let root = repository(BOUNDARIES, &["backend/a.rs", "frontend/b.ts"], "feat: both");
    let plan = plan(root.path());

    let boundary = &plan["change"]["boundary"];
    assert_eq!(boundary["status"], "crossed", "{plan}");
    assert_eq!(boundary["level"], "error");
    assert_eq!(
        boundary["groups_touched"],
        serde_json::json!(["backend", "frontend"])
    );
    assert_eq!(boundary["examples"]["backend"][0], "backend/a.rs");
    assert!(added_labels(&plan).contains(&"aethyme/boundary:crossed".to_string()));
    let body = comment_body(&plan);
    assert!(
        body.contains("Boundary **crossed**: backend, frontend"),
        "{body}"
    );
}

#[test]
fn plan_does_not_label_an_allowed_change() {
    for files in [
        &["backend/a.rs"][..],
        &["backend/a.rs", "docs/a.md", "contracts/c.json"][..],
    ] {
        let root = repository(BOUNDARIES, files, "feat: allowed");
        let plan = plan(root.path());
        assert_eq!(plan["change"]["boundary"]["status"], "allowed", "{plan}");
        assert!(
            !added_labels(&plan)
                .iter()
                .any(|label| label.starts_with("aethyme/boundary")),
            "{plan}"
        );
        assert!(!comment_body(&plan).contains("Boundary"), "{plan}");
    }
}

#[test]
fn plan_off_mode_measures_but_labels_and_says_nothing() {
    let policy = BOUNDARIES.replace("level = \"error\"", "level = \"off\"");
    let root = repository(&policy, &["backend/a.rs", "frontend/b.ts"], "feat: both");
    let plan = plan(root.path());
    assert_eq!(plan["change"]["boundary"]["status"], "crossed");
    assert!(
        !added_labels(&plan)
            .iter()
            .any(|label| label.starts_with("aethyme/boundary")),
        "{plan}"
    );
    assert!(!comment_body(&plan).contains("Boundary"));
}

#[test]
fn plan_records_a_trailer_exemption_in_the_finding_and_the_comment() {
    let root = repository(
        BOUNDARIES,
        &["backend/a.rs", "frontend/b.ts"],
        "feat: both\n\nBoundary-Exempt: generated client",
    );
    let plan = plan(root.path());
    let boundary = &plan["change"]["boundary"];
    assert_eq!(boundary["status"], "crossed");
    assert_eq!(boundary["exemptions"][0]["source"], "trailer");
    assert_eq!(boundary["exemptions"][0]["detail"], "generated client");
    assert!(comment_body(&plan).contains("exempt by trailer"));
}

#[test]
fn a_rule_on_groups_labels_a_crossing_and_never_waives_it() {
    let policy = format!(
        "{BOUNDARIES}[review.trigger]\nenabled = true\n\
         [[review.trigger.rule]]\nname = \"split-it\"\ngroups_all = [\"backend\", \"frontend\"]\n\
         labels = [\"needs-split\"]\n\
         [[review.trigger.rule]]\nname = \"waive-small\"\nwaive = [\"code\"]\nmax_tier = \"trivial\"\n"
    );
    let root = repository(&policy, &["backend/a.rs", "frontend/b.ts"], "feat: both");
    let plan = plan(root.path());
    assert!(
        added_labels(&plan).contains(&"aethyme/needs-split".to_string()),
        "{plan}"
    );
    assert_eq!(plan["rule_actions"]["waivers"], serde_json::json!([]));
    // Refused: in this fixture the undetermined fork inputs name the first
    // reason; the crossing guard itself is covered by the review_trigger unit
    // tests.
    assert!(
        !plan["rule_actions"]["refused_waivers"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{plan}"
    );
}

#[test]
fn check_fails_a_crossing_in_error_mode_and_names_groups_and_paths() {
    let root = repository(BOUNDARIES, &["backend/a.rs", "frontend/b.ts"], "feat: both");
    let output = check(root.path(), &[]);
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["refused"], true, "{stdout}");
    assert_eq!(report["boundary"]["status"], "crossed");
    assert!(
        report["message"].as_str().unwrap().contains("backend/a.rs"),
        "{stdout}"
    );
}

#[test]
fn check_passes_an_allowed_change_and_a_warning_mode_crossing() {
    let root = repository(BOUNDARIES, &["backend/a.rs", "docs/a.md"], "feat: allowed");
    let output = check(root.path(), &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let warning = BOUNDARIES.replace("level = \"error\"", "level = \"warning\"");
    let root = repository(&warning, &["backend/a.rs", "frontend/b.ts"], "feat: both");
    let output = check(root.path(), &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["boundary"]["status"], "crossed");
    assert_eq!(report["refused"], false);
}

#[test]
fn check_honors_a_label_and_a_trailer_and_records_them() {
    let root = repository(BOUNDARIES, &["backend/a.rs", "frontend/b.ts"], "feat: both");
    let labelled = check(root.path(), &["--label", "Aethyme/Boundary-Exempt"]);
    assert!(
        labelled.status.success(),
        "{}",
        String::from_utf8_lossy(&labelled.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&labelled.stdout).unwrap();
    assert_eq!(report["boundary"]["exemptions"][0]["source"], "label");
    let unrelated = check(root.path(), &["--label", "unrelated"]);
    assert!(!unrelated.status.success());

    let root = repository(
        BOUNDARIES,
        &["backend/a.rs", "frontend/b.ts"],
        "feat: both\n\nBoundary-Exempt: one-off migration",
    );
    let trailer = check(root.path(), &[]);
    assert!(
        trailer.status.success(),
        "{}",
        String::from_utf8_lossy(&trailer.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&trailer.stdout).unwrap();
    assert_eq!(
        report["boundary"]["exemptions"][0]["detail"],
        "one-off migration"
    );
}

#[test]
fn check_reads_the_policy_from_the_base_so_a_change_cannot_loosen_it() {
    let root = repository(BOUNDARIES, &["backend/a.rs", "frontend/b.ts"], "feat: both");
    // The change itself switches the boundary off.
    std::fs::write(
        root.path().join(".aethyme/config.toml"),
        BOUNDARIES.replace("level = \"error\"", "level = \"off\""),
    )
    .unwrap();
    git(root.path(), &["commit", "-qam", "loosen the boundary"]);
    let output = check(root.path(), &[]);
    assert!(
        !output.status.success(),
        "the change loosened its own boundary"
    );
    // Trying a policy before it is merged is explicit.
    let trial = check(root.path(), &["--worktree-policy"]);
    assert!(trial.status.success());
}

#[test]
fn check_passes_when_the_base_has_no_boundaries_and_needs_no_broker_state() {
    let root = repository(
        "[review.projection]\nenabled = true\n",
        &["backend/a.rs", "frontend/b.ts"],
        "feat: both",
    );
    let output = check(root.path(), &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["configured"], false);
}

#[test]
fn check_requires_a_base() {
    let root = repository(BOUNDARIES, &["backend/a.rs"], "feat: one");
    let output = run(
        root.path(),
        &["advanced", "review", "boundary-check", "--json"],
    );
    assert!(!output.status.success());
}

#[test]
fn check_errors_on_an_unresolvable_base_instead_of_passing() {
    let root = repository(BOUNDARIES, &["backend/a.rs", "frontend/b.ts"], "feat: both");
    let output = run(
        root.path(),
        &[
            "advanced",
            "review",
            "boundary-check",
            "--base",
            "no-such-ref",
            "--json",
        ],
    );
    assert!(!output.status.success(), "must not pass on a bad base");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("\"refused\": false"),
        "a bad base reported a verdict: {stdout}"
    );
    assert!(
        !(stderr.is_empty() && stdout.is_empty()),
        "no error was reported"
    );
}

#[test]
fn check_reads_a_yaml_policy_like_the_push_path_and_refuses_ambiguity() {
    // The loader accepts `.aethyme/config.yaml`; a TOML-only reader would see
    // no policy and pass.
    let root = repository("", &["backend/a.rs", "frontend/b.ts"], "feat: both");
    let path = root.path();
    git(path, &["checkout", "-q", "main"]);
    std::fs::remove_file(path.join(".aethyme/config.toml")).unwrap();
    std::fs::write(
        path.join(".aethyme/config.yaml"),
        "review:\n  boundaries:\n    level: error\n    groups:\n      backend: [\"backend/**\"]\n      frontend: [\"frontend/**\"]\n",
    )
    .unwrap();
    git(path, &["add", "-A"]);
    git(path, &["commit", "-qm", "yaml policy"]);
    git(path, &["checkout", "-q", "-b", "change2"]);
    for file in ["backend/a.rs", "frontend/b.ts"] {
        std::fs::create_dir_all(path.join(file).parent().unwrap()).unwrap();
        std::fs::write(path.join(file), "y\n").unwrap();
    }
    git(path, &["add", "-A"]);
    git(path, &["commit", "-qm", "feat: both"]);
    let refused = check(path, &[]);
    assert!(!refused.status.success(), "yaml policy was ignored");

    // Two formats committed together is an error, never a silent default.
    git(path, &["checkout", "-q", "main"]);
    std::fs::write(path.join(".aethyme/config.toml"), "schema = 1\n").unwrap();
    git(path, &["add", "-A"]);
    git(path, &["commit", "-qm", "twin"]);
    git(path, &["checkout", "-q", "change2"]);
    git(path, &["rebase", "-q", "main"]);
    let ambiguous = check(path, &[]);
    assert!(!ambiguous.status.success(), "ambiguous config passed");
}
