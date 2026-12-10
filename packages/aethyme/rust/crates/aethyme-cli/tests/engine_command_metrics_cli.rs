//! Phase 0 of `docs/architecture/main-graph.md`, driven through the built
//! router: `explore` ranks source text without opening the symbol graph store,
//! and the engine-dispatched commands (`explore`, `graph *`) append a row to
//! `.aethyme/logs/command-metrics.jsonl` with their phase spans.

use std::path::Path;
use std::process::{Command, Output, Stdio};

fn git(cwd: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

/// A git repository with one source file and an enrolled `.aethyme`
/// directory holding a placeholder where the graph store would live.
fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/session_hook.ts"),
        "export function handleSessionStart(event: string) {\n  return event;\n}\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    // Not a redb database: any attempt to open it as the graph store fails.
    std::fs::write(root.join(".aethyme/graph_store.redb"), "placeholder").unwrap();
    tmp
}

fn aethyme(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .args(args)
        .current_dir(cwd)
        .env_remove("AETHYME_REPO")
        .env(
            "AETHYME_CHAU7_MCP_BRIDGE",
            "/__aethyme_test_no_chau7_bridge__",
        )
        .stdin(Stdio::null())
        .output()
        .expect("run aethyme")
}

fn metric_rows(root: &Path) -> Vec<serde_json::Value> {
    let path = root.join(".aethyme/logs/command-metrics.jsonl");
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).expect("row parses"))
        .collect()
}

/// Whether `row` recorded span `name`, whether its timing or its count survived
/// the row compaction (a span under a millisecond keeps only its count).
fn ran_span(row: &serde_json::Value, name: &str) -> bool {
    row["phase_timings_ms"][name].is_u64() || row["phase_counts"][name].is_u64()
}

const EXPLORE: &[&str] = &[
    "explore",
    "--request",
    "where is handleSessionStart",
    "--format",
    "answer-json",
    "--show-observability",
];

#[test]
fn explore_ranks_text_without_opening_the_symbol_graph_store() {
    let tmp = fixture();
    let output = aethyme(tmp.path(), EXPLORE);
    assert!(output.status.success(), "{output:?}");
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        answer["degraded_reasons"],
        serde_json::json!(["graph_store_not_used"])
    );
    assert_eq!(answer["observability"]["graph_store"]["status"], "not_used");
    let reason = answer["trust_policy"]["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("Text-search ranking (no symbol graph)"),
        "{reason}"
    );
    assert!(!answer.to_string().contains("The graph is unavailable"));
    let hint = &answer["navigation_hints"][0];
    assert!(
        hint["path"]
            .as_str()
            .unwrap_or_default()
            .ends_with("session_hook.ts"),
        "{answer}"
    );

    // The planted store is garbage, so opening it would have been timed.
    let rows = metric_rows(tmp.path());
    let row = rows
        .iter()
        .find(|row| row["command"] == "explore")
        .expect("an explore row");
    assert_eq!(row["explore_mode"], "text_search");
    assert!(!ran_span(row, "graph_store_open"), "{row}");
    assert!(!ran_span(row, "explore_graph_query"), "{row}");
    assert!(ran_span(row, "explore_source_search"), "{row}");
    assert!(ran_span(row, "explore_render"), "{row}");
}

#[test]
fn use_graph_is_the_only_way_back_to_the_store() {
    let tmp = fixture();
    let mut args = EXPLORE.to_vec();
    args.push("--use-graph");
    let output = aethyme(tmp.path(), &args);
    assert!(output.status.success(), "{output:?}");
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_ne!(
        answer["observability"]["graph_store"]["status"], "not_used",
        "{answer}"
    );

    let rows = metric_rows(tmp.path());
    let row = rows
        .iter()
        .find(|row| row["command"] == "explore")
        .expect("an explore row");
    assert_eq!(row["explore_mode"], "experimental_graph");
    assert!(ran_span(row, "graph_store_open"), "{row}");
    assert!(ran_span(row, "explore_graph_query"), "{row}");
}

#[test]
fn graph_commands_record_a_row_named_for_the_subcommand_and_never_its_arguments() {
    let tmp = fixture();
    let repo = tmp.path().to_str().unwrap();
    let output = aethyme(tmp.path(), &["graph", "callers", repo, "SecretSymbolName"]);
    assert!(
        !output.status.success(),
        "no store: the command must refuse"
    );

    let rows = metric_rows(tmp.path());
    let row = rows
        .iter()
        .find(|row| row["command"] == "graph.callers")
        .expect("a graph row");
    assert_ne!(row["exit"], 0, "{row}");
    assert!(ran_span(row, "graph_store_open"), "{row}");
    let log =
        std::fs::read_to_string(tmp.path().join(".aethyme/logs/command-metrics.jsonl")).unwrap();
    assert!(!log.contains("SecretSymbolName"), "{log}");
}

#[test]
fn an_unenrolled_repository_gets_no_trace_from_explore() {
    let tmp = fixture();
    std::fs::remove_dir_all(tmp.path().join(".aethyme")).unwrap();
    let output = aethyme(tmp.path(), EXPLORE);
    assert!(output.status.success(), "{output:?}");
    assert!(!tmp.path().join(".aethyme").exists());
}
