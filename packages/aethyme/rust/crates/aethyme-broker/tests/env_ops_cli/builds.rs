//! `env prebuild`, `cache`, `sweep`, `budgets` and `calibrate`: what they
//! report from what was built and measured.

use super::fixture::{COMPOSE, Fixture};

/// A hooks component with a template, and a prebuild of it.
const TEMPLATE: &str = r#"
schema = 1
[[profiles]]
name = "p"
[[profiles.components]]
name = "db"
runtime = "hooks"
provision = 'true'
destroy = 'true'
template = 'echo template >> "@RAN@"'
template_destroy = 'true'
template_inputs = ["db/**"]

[[prebuild]]
name = "db"
profile = "p"
component = "db"
"#;

const NONE_DECLARED: &str = "the default branch declares no [[prebuild]] entries\n";

fn text(fixture: &Fixture, args: &[&str]) -> String {
    let output = fixture.run(args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_repository_without_prebuilds_or_cache_entries_says_so() {
    let fixture = Fixture::new(COMPOSE);
    assert_eq!(text(&fixture, &["env", "prebuild"]), NONE_DECLARED);
    assert_eq!(text(&fixture, &["env", "prebuild", "--run"]), NONE_DECLARED);
    assert_eq!(text(&fixture, &["env", "cache"]), "cache is empty\n");
    assert_eq!(
        text(&fixture, &["env", "cache", "prune"]),
        "evicted 0 entr(ies)\n"
    );
    assert_eq!(text(&fixture, &["env", "sweep"]), "nothing to sweep\n");
    let refused = fixture.refused(&["env", "cache", "drop"], 2, "usage");
    assert_eq!(refused["message"], "unknown env cache action \"drop\"");
    assert_eq!(
        fixture.ok(&["env", "cache", "list"])["entries"],
        serde_json::json!([])
    );
}

#[test]
fn a_prebuild_builds_once_and_its_template_is_listed() {
    let fixture = Fixture::new(TEMPLATE);
    fixture.commit("db/schema.sql", "one\n");
    let before = text(&fixture, &["env", "prebuild"]);
    assert!(before.contains("default_branch @ -"), "{before}");
    assert!(!before.contains("last build"), "{before}");

    let built = fixture.ok(&["env", "prebuild", "--run"]);
    assert_eq!(built["prebuilds"][0]["result"], "built", "{built}");
    assert_eq!(fixture.ran(), "template\n");
    let digest = built["prebuilds"][0]["digest"]
        .as_str()
        .unwrap()
        .to_string();

    let again = text(&fixture, &["env", "prebuild", "--run", "--name", "db"]);
    assert!(
        again.starts_with(&format!("  {:<20} ", "db")) && again.contains(&digest[..12]),
        "{again}"
    );
    assert_eq!(fixture.ran(), "template\n", "nothing is built twice");

    let after = text(&fixture, &["env", "prebuild"]);
    let head = fixture.git(&["rev-parse", "HEAD"]);
    assert!(
        after.contains(&format!(
            "default_branch @ {}  last build ok in ",
            &head[..12]
        )),
        "{after}"
    );
    let value = fixture.ok(&["env", "prebuild"]);
    assert_eq!(value["prebuilds"][0]["component"], "db");
    assert_eq!(value["prebuilds"][0]["state"]["commit"], head.as_str());

    let listed = fixture.ok(&["env", "cache"]);
    assert_eq!(listed["entries"].as_array().unwrap().len(), 1, "{listed}");
    let entry = &listed["entries"][0];
    let line = text(&fixture, &["env", "cache"]);
    assert_eq!(
        line,
        format!(
            "  {:<8} {:<16} {} {:>10} bytes\n",
            entry["kind"].as_str().unwrap(),
            "db",
            entry["digest"].as_str().unwrap(),
            entry["bytes"].as_u64().unwrap()
        )
    );

    let refused = fixture.refused(&["env", "prebuild", "--run", "--name", "zz"], 6, "io_error");
    assert_eq!(
        refused["message"],
        "the default branch declares no [[prebuild]] named \"zz\""
    );
}

#[test]
fn a_failed_or_unapproved_prebuild_is_not_success() {
    let failing = TEMPLATE.replace("echo template >> \"@RAN@\"", "exit 9");
    let fixture = Fixture::new(&failing);
    let (code, value) = fixture.json(&["env", "prebuild", "--run"]);
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["prebuilds"][0]["result"], "failed", "{value}");
    let status = text(&fixture, &["env", "prebuild"]);
    assert!(status.contains("  last build failed in "), "{status}");

    let fixture = Fixture::new(TEMPLATE);
    fixture.commit(
        ".aethyme/config.toml",
        "[environments]\nrequire_approval = true\n",
    );
    let (code, value) = fixture.json(&["env", "prebuild", "--run"]);
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["prebuilds"][0]["result"], "not_approved", "{value}");
    assert_eq!(fixture.ran(), "");
}

/// Twelve successful `up.stack` runs of five seconds and two failures.
fn record_runs(fixture: &Fixture, repository: &str) {
    // A first command that writes creates the store.
    fixture.ok(&["env", "sweep"]);
    let store = rusqlite::Connection::open(fixture.state.join("environments.db")).unwrap();
    for ok in [1; 12].into_iter().chain([0; 2]) {
        store
            .execute(
                "INSERT INTO environment_timings (repository, metric, env_id, at, seconds, ok)
                 VALUES (?1, 'up.cold', 'e', 1, 5.0, ?2)",
                rusqlite::params![repository, ok],
            )
            .unwrap();
    }
}

fn budgeted(seconds: u64) -> String {
    format!("{COMPOSE}\n[budgets.seconds]\n\"up.cold\" = {seconds}\n")
}

#[test]
fn budgets_report_each_metric_against_its_budget() {
    let fixture = Fixture::new(COMPOSE);
    assert_eq!(
        text(&fixture, &["env", "budgets"]),
        "no budgets declared and nothing recorded yet\n"
    );
    fixture.write(".aethyme/environments.toml", &budgeted(1));
    let value = fixture.ok(&["env", "budgets"]);
    assert_eq!(value["schema"], "aethyme.env-budgets/v1");
    record_runs(&fixture, value["repository"].as_str().unwrap());
    let out = text(&fixture, &["env", "budgets"]);
    assert!(
        out.starts_with(&format!(
            "  {:<28} {:<9} n={:<4} p50 {:>8} p95 {:>8} budget {:>6} s",
            "up.cold", "over", 12, "5.0", "5.0", 1
        )),
        "{out}"
    );
    assert!(
        out.ends_with("\n      2 failed run(s) kept apart\n"),
        "{out}"
    );
    let refused = fixture.refused(&["env", "budgets", "--act"], 3, "outcomes_not_enabled");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("has no [budgets.outcomes]"),
        "{refused}"
    );
}

#[test]
fn calibrate_proposes_budgets_even_without_memory_history() {
    let fixture = Fixture::new(&budgeted(100));
    let refused = fixture.refused(&["env", "calibrate"], 3, "insufficient_history");
    assert_eq!(
        refused["message"],
        "insufficient history: every profile has fewer than 10 samples (stack)"
    );
    let repository = fixture.ok(&["env", "budgets"])["repository"]
        .as_str()
        .unwrap()
        .to_string();
    record_runs(&fixture, &repository);
    let value = fixture.ok(&["env", "calibrate"]);
    assert_eq!(value["schema"], "aethyme.env-calibrate/v1");
    assert!(value["calibration"].is_null(), "{value}");
    assert_eq!(value["budgets"][0]["proposed"], 8, "{value}");
    let out = text(&fixture, &["env", "calibrate"]);
    assert!(
        out.starts_with(&format!(
            "no units or limits proposed: insufficient history: every profile has fewer than 10 samples (stack)\n  budget {:<24} tighten 100 -> 8 s (p50 5.0, p95 5.0, n=12)\n",
            "up.cold"
        )),
        "{out}"
    );
    assert!(out.contains("+\"up.cold\" = 8"), "{out}");
}

#[test]
fn calibrate_sizes_units_from_the_samples_or_says_why_not() {
    let second = "\n[[profiles]]\nname = \"other\"\nunits = 1\n";
    let fixture = Fixture::new(COMPOSE);
    let id = fixture.up(&[]);
    let store = rusqlite::Connection::open(fixture.state.join("environments.db")).unwrap();
    for _ in 0..12 {
        store
            .execute(
                "INSERT INTO environment_samples
                   (env_id, repository, profile, at, bytes, cpu_pct, method)
                 SELECT env_id, repository, profile, 1, 536870912, 1.0, 'engine'
                 FROM environments WHERE env_id = ?1",
                rusqlite::params![id],
            )
            .unwrap();
    }
    let line = format!(
        "  {:<16} {:>4} samples  p95 {:>8}  units 1\n",
        "stack", 12, "512 MiB"
    );
    let out = text(&fixture, &["env", "calibrate"]);
    assert!(out.starts_with("host memory "), "{out}");
    assert!(out.contains(" (50%), unit 512 MiB\n"), "{out}");
    assert!(out.contains(&line), "{out}");
    assert!(!out.contains("no units or limits"), "{out}");
    let value = fixture.ok(&["env", "calibrate"]);
    assert_eq!(value["calibration"]["profiles"][0]["proposed_units"], 1);

    let small = text(
        &fixture,
        &["env", "calibrate", "--ram-fraction", "0.000001"],
    );
    assert!(
        small.contains("no units or limits proposed: the budget ("),
        "{small}"
    );
    assert!(
        small.contains("is smaller than one unit (536870912 bytes)\n"),
        "{small}"
    );

    fixture.write(".aethyme/environments.toml", &format!("{COMPOSE}{second}"));
    let thin = text(&fixture, &["env", "calibrate"]);
    assert!(
        thin.contains("insufficient history (< 10 samples): other\n"),
        "{thin}"
    );
    assert!(
        thin.contains("no units or limits proposed: capacity-consuming profile(s) other have fewer than 10 samples\n"),
        "{thin}"
    );
}

#[test]
fn verbs_that_read_the_file_refuse_one_that_does_not_validate() {
    let fixture = Fixture::new("schema = 9\n");
    for verb in ["budgets", "calibrate", "infer"] {
        let refused = fixture.refused(&["env", verb], 4, "invalid_environments_file");
        assert_eq!(
            refused["message"],
            ".aethyme/environments.toml has validation problems"
        );
    }
}
