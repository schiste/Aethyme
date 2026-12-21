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
    register(root);
    // Not a redb database: any attempt to open it as the graph store fails.
    std::fs::write(root.join(".aethyme/graph_store.redb"), "placeholder").unwrap();
    tmp
}

/// The broker's repository identity marker: state a repository cannot commit,
/// which is what enrolls it for metrics.
fn register(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let marker = root.join(".git/aethyme-repository-uuid");
    std::fs::write(
        &marker,
        "AETHYME-REPO-UUID-V1\n7b1d3c52-4f0e-4a63-9c1d-2e5a8b6f0d14\n",
    )
    .unwrap();
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();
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
    std::fs::remove_file(tmp.path().join(".git/aethyme-repository-uuid")).unwrap();
    let output = aethyme(tmp.path(), EXPLORE);
    assert!(output.status.success(), "{output:?}");
    assert!(!tmp.path().join(".aethyme").exists());
}

/// A cloned repository can commit `.aethyme` without a broker identity, and
/// can commit `.aethyme/logs` or the log as a symlink: none of it may make
/// explore append to a file outside the repository.
#[test]
fn a_committed_aethyme_directory_or_symlink_never_receives_or_redirects_a_row() {
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim.txt");
    std::fs::write(&victim, "untouched\n").unwrap();

    // No broker identity: a committed `.aethyme` is not enrollment.
    let unregistered = fixture();
    std::fs::remove_file(unregistered.path().join(".git/aethyme-repository-uuid")).unwrap();
    assert!(aethyme(unregistered.path(), EXPLORE).status.success());
    assert!(!unregistered.path().join(".aethyme/logs").exists());

    // Registered, but the log is a symlink to a file outside the repository.
    let file_link = fixture();
    std::fs::create_dir_all(file_link.path().join(".aethyme/logs")).unwrap();
    std::os::unix::fs::symlink(
        &victim,
        file_link.path().join(".aethyme/logs/command-metrics.jsonl"),
    )
    .unwrap();
    assert!(aethyme(file_link.path(), EXPLORE).status.success());

    // Registered, but `.aethyme/logs` is a symlink to a directory outside.
    let dir_link = fixture();
    let elsewhere = outside.path().join("logs");
    std::fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, dir_link.path().join(".aethyme/logs")).unwrap();
    assert!(aethyme(dir_link.path(), EXPLORE).status.success());
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());

    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched\n");
}

/// `graph related` reads the stored main import map; it records one
/// `graph.related` row with the reader spans, and the path argument never
/// reaches the row.
#[test]
fn graph_related_records_one_row_with_the_reader_spans() {
    let tmp = fixture();
    let root = tmp.path();
    git(root, &["add", "src"]);
    git(
        root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "-m",
            "one",
        ],
    );
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    let store = tempfile::tempdir().expect("map store");
    let with_store = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_aethyme"))
            .args(args)
            .current_dir(root)
            .env_remove("AETHYME_REPO")
            .env("AETHYME_MAIN_GRAPH_DIR", store.path())
            .env(
                "AETHYME_CHAU7_MCP_BRIDGE",
                "/__aethyme_test_no_chau7_bridge__",
            )
            .stdin(Stdio::null())
            .output()
            .expect("run aethyme")
    };
    // The build lane skips (exit 0) when the shared host build pool has no
    // room within five seconds, so ask again until it has built.
    let mut built_report = String::new();
    for _ in 0..12 {
        let built = with_store(&["broker", "advanced", "main-graph", "build", "--force"]);
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        built_report = String::from_utf8_lossy(&built.stdout).into_owned();
        if built_report.contains("Built") || built_report.contains("built") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    assert!(
        built_report.contains("uilt") && !built_report.contains("Skipped"),
        "{built_report}"
    );

    let output = with_store(&["graph", "related", "src/session_hook.ts", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report = String::from_utf8_lossy(&output.stdout);
    assert!(report.contains("\"status\": \"complete\""), "{report}");

    let rows = metric_rows(root);
    let related: Vec<_> = rows
        .iter()
        .filter(|row| row["command"] == "graph.related")
        .collect();
    assert_eq!(related.len(), 1, "{rows:?}");
    let row = related[0];
    for span in [
        "main_graph_related_resolve",
        "main_graph_related_load",
        "main_graph_related_query",
    ] {
        assert!(ran_span(row, span), "{span} missing in {row}");
    }
    let log = std::fs::read_to_string(root.join(".aethyme/logs/command-metrics.jsonl")).unwrap();
    assert!(!log.contains("session_hook"), "{log}");
}

#[path = "engine_command_metrics_cli/knowledge.rs"]
mod knowledge;
