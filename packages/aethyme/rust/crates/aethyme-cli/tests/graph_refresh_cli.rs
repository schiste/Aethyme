use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Aethyme Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Aethyme Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn commit_all(repo: &Path, message: &str) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", message]);
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let temporary = tempfile::tempdir().unwrap();
    let repo = temporary.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    fs::create_dir_all(repo.join(".aethyme")).unwrap();
    fs::write(
        repo.join(".aethyme/config.toml"),
        "[graph]\nauthority='committed_fragments'\nrepository='fixture'\n",
    )
    .unwrap();
    fs::write(
        repo.join(".aethyme/engine-version"),
        format!("{}\n", env!("CARGO_PKG_VERSION")),
    )
    .unwrap();
    fs::write(
        repo.join(".gitignore"),
        ".aethyme/broker.db*\n.aethyme/logs/\n.aethyme/run/\n.aethyme/graph_store.redb\n.aethyme/graph_store.redb.staging\n",
    )
    .unwrap();
    fs::write(repo.join("app.py"), "def answer():\n    return 1\n").unwrap();
    commit_all(&repo, "fixture");
    (temporary, repo)
}

fn run(repo: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .args(args)
        .current_dir(repo)
        .env_remove("AETHYME_ROOT")
        .env("XDG_CONFIG_HOME", repo.join("empty-config"))
        .output()
        .unwrap()
}

fn run_with_cache(repo: &Path, cache: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .args(args)
        .current_dir(repo)
        .env_remove("AETHYME_ROOT")
        .env("XDG_CONFIG_HOME", repo.join("empty-config"))
        .env("AETHYME_HOST_CACHE_DIR", cache)
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn plan(repo: &Path) -> Value {
    serde_json::from_str(&success(run(
        repo,
        &["graph", "refresh", "plan", "--repo", ".", "--json"],
    )))
    .unwrap()
}

#[test]
fn plan_is_read_only_deterministic_and_contains_no_absolute_paths_or_source() {
    let (_temporary, repo) = fixture();
    let before = git(&repo, &["status", "--porcelain"]);
    let first = plan(&repo);
    let second = plan(&repo);
    let mut first_authority = first.clone();
    let mut second_authority = second.clone();
    first_authority
        .as_object_mut()
        .unwrap()
        .remove("performance");
    second_authority
        .as_object_mut()
        .unwrap()
        .remove("performance");
    assert_eq!(first_authority, second_authority);
    assert_eq!(first["schema_version"], 1);
    assert_eq!(first["canonical_repository"], "fixture");
    assert_eq!(first["compatibility"], "compatible");
    assert_eq!(first["safe_to_execute"], true);
    assert_eq!(first["work"]["disposable_clones"], 1);
    assert_eq!(first["work"]["source_index_runs"], 1);
    assert!(
        first["performance"]["source_indexing"]["bytes_read"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(
        first["performance"]["fragment_serialization"]["bytes_written"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(first["performance"]["counts"]["files"].as_u64().unwrap() >= 1);
    assert!(first["changes"].as_array().unwrap().len() >= 2);
    assert_eq!(first["derived_store"]["status"], "missing");
    assert_eq!(git(&repo, &["status", "--porcelain"]), before);
    let encoded = serde_json::to_string(&first).unwrap();
    assert!(!encoded.contains(&repo.display().to_string()), "{encoded}");
    assert!(!encoded.contains("return 1"), "{encoded}");
}

#[test]
fn confirmed_execute_refreshes_fragments_then_materializes_the_local_store() {
    let (_temporary, repo) = fixture();
    let planned = plan(&repo);
    let digest = planned["plan_sha256"].as_str().unwrap();

    let mismatch = run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            &"0".repeat(64),
        ],
    );
    assert!(!mismatch.status.success());
    assert!(!repo.join(".aethyme/graph_store.redb").exists());

    success(run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            digest,
        ],
    ));
    assert!(repo.join(".aethyme/graph/app.py.bin").is_file());
    assert!(repo.join(".aethyme/graph_store.redb").is_file());

    let status: Value = serde_json::from_str(&success(run(
        &repo,
        &["graph", "status", "--repo", ".", "--json"],
    )))
    .unwrap();
    assert_eq!(status["derived_store"]["status"], "current");
    assert_eq!(status["fragments"]["working_tree_matches_proposal"], true);
    assert!(status["next_action"].as_str().unwrap().contains("commit"));

    commit_all(&repo, "refresh graph");
    let current = plan(&repo);
    assert_eq!(current["fragments"]["status"], "passed");
    assert_eq!(current["changes"], serde_json::json!([]));
}

#[test]
fn committed_coverage_and_units_are_bound_to_the_source_tree() {
    let (_temporary, repo) = fixture();
    fs::write(
        repo.join("app.py"),
        "# leading comment\ndef answer():\n    return 1\n",
    )
    .unwrap();
    commit_all(&repo, "source change");

    let planned = plan(&repo);
    success(run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            planned["plan_sha256"].as_str().unwrap(),
        ],
    ));
    let indexed_revision = git(&repo, &["rev-parse", "HEAD"]);
    commit_all(&repo, "commit graph artifacts");
    let graph_revision = git(&repo, &["rev-parse", "HEAD"]);
    assert_ne!(indexed_revision, graph_revision);

    let status: Value = serde_json::from_str(&success(run(
        &repo,
        &["graph", "status", "--repo", ".", "--json"],
    )))
    .unwrap();
    assert_eq!(status["coverage"]["available"], true);
    assert_eq!(status["fragments"]["status"], "passed");
    assert_eq!(status["transport_healthy"], true);
    assert_eq!(status["healthy"], false);
    assert_eq!(status["action_required"], true);
    assert!(
        status["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| { reason == "majority_question_prerequisites_not_observed" })
    );
    // A valid committed artifact is not sufficient to pass a scripted human
    // status check when its actual indexed content lacks prerequisites.
    let human_status = run(&repo, &["graph", "status", "--repo", "."]);
    assert!(!human_status.status.success());
    assert!(String::from_utf8_lossy(&human_status.stdout).contains("transport healthy: true"));
    assert_eq!(status["question_capabilities"]["schema_version"], 1);
    assert_eq!(
        status["question_capabilities"]["grants_ci_selection_authority"],
        false
    );
    assert_eq!(
        status["question_capabilities"]["by_language"]["python"]["session_navigation"]["state"],
        "partial"
    );
    assert_eq!(
        status["question_capabilities"]["majority_has_observed_question"],
        false
    );
    assert_eq!(status["coverage"]["source_revision"], indexed_revision);
    assert_eq!(status["coverage"]["indexed_revision"], indexed_revision);
    assert!(status["coverage"]["source_tree_sha256"].is_string());
    assert_eq!(status["coverage"]["safe_to_use"], false);
    success(run(
        &repo,
        &["graph", "materialize", "--repo", ".", "--json"],
    ));
    let materialized: Value = serde_json::from_str(&success(run(
        &repo,
        &["graph", "status", "--repo", ".", "--json"],
    )))
    .unwrap();
    assert_eq!(materialized["derived_store"]["action"], "none");
    assert_eq!(materialized["transport_healthy"], true);
    assert_eq!(materialized["healthy"], false);
    assert!(
        !materialized["next_action"]
            .as_str()
            .unwrap()
            .contains("refresh plan")
    );
    assert!(
        materialized["next_action"]
            .as_str()
            .unwrap()
            .contains("question_capabilities")
    );
    assert!(
        !run(&repo, &["graph", "status", "--repo", "."])
            .status
            .success()
    );
    assert!(
        status["coverage"]["gaps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|gap| gap == "excluded_files")
    );

    let first: Value = serde_json::from_str(&success(run(
        &repo,
        &["graph", "units", "--repo", ".", "--json", "--limit", "1"],
    )))
    .unwrap();
    assert_eq!(first["source_revision"], graph_revision);
    assert_eq!(first["indexed_revision"], indexed_revision);
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert!(first["next_cursor"].is_string());
    let first_json = serde_json::to_string(&first).unwrap();
    assert!(!first_json.contains("return 1"));

    let second: Value = serde_json::from_str(&success(run(
        &repo,
        &[
            "graph",
            "units",
            "--repo",
            ".",
            "--json",
            "--limit",
            "1",
            "--cursor",
            first["next_cursor"].as_str().unwrap(),
        ],
    )))
    .unwrap();
    assert!(
        second["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "function")
    );
    assert!(second["next_cursor"].is_null());

    let cursor = first["next_cursor"].as_str().unwrap().to_owned();
    fs::write(repo.join(".aethyme/graph/sidecar"), b"graph-only commit\n").unwrap();
    commit_all(&repo, "move graph HEAD without changing source");
    let mismatch = run(
        &repo,
        &[
            "graph", "units", "--repo", ".", "--json", "--cursor", &cursor,
        ],
    );
    assert!(!mismatch.status.success());
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("cursor revision"));
}

#[test]
fn materialize_rebuilds_only_the_local_store_from_verified_committed_fragments() {
    let (_temporary, repo) = fixture();
    let planned = plan(&repo);
    let digest = planned["plan_sha256"].as_str().unwrap();
    success(run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            digest,
        ],
    ));
    commit_all(&repo, "commit graph");
    fs::remove_file(repo.join(".aethyme/graph_store.redb")).unwrap();
    let before = git(&repo, &["status", "--porcelain"]);

    let report: Value = serde_json::from_str(&success(run(
        &repo,
        &["graph", "materialize", "--repo", ".", "--json"],
    )))
    .unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["canonical_repository"], "fixture");
    assert_eq!(report["fragment_status"], "passed");
    assert_eq!(report["action"], "materialize_after_fragment_verification");
    assert_eq!(report["work"]["disposable_clones"], 0);
    assert_eq!(report["work"]["source_index_runs"], 0);
    assert_eq!(report["source_head"], git(&repo, &["rev-parse", "HEAD"]));
    assert!(report["file_count"].as_u64().unwrap() >= 1);
    assert!(
        report["performance"]["redb_materialization"]["bytes_read"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(
        report["performance"]["redb_materialization"]["bytes_written"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(report["performance"]["counts"]["nodes"].as_u64().unwrap() >= 1);
    assert!(report["performance"]["counts"]["edges"].is_number());
    assert!(repo.join(".aethyme/graph_store.redb").is_file());
    assert_eq!(git(&repo, &["status", "--porcelain"]), before);

    let current: Value = serde_json::from_str(&success(run(
        &repo,
        &["graph", "materialize", "--repo", ".", "--json"],
    )))
    .unwrap();
    assert_eq!(current["action"], "none");
    assert_eq!(
        current["performance"]["redb_materialization"]["bytes_written"],
        0
    );

    let explored: Value = serde_json::from_str(&success(run(
        &repo,
        &[
            "explore",
            "--repo",
            ".",
            "--request",
            "locate the answer function",
            "--format",
            "answer-json",
            "--show-observability",
            "--use-graph",
        ],
    )))
    .unwrap();
    let performance = &explored["observability"]["performance"];
    assert!(performance["repository_discovery_elapsed_us"].is_number());
    assert!(performance["graph_store_open_elapsed_us"].is_number());
    assert!(performance["query_execution_elapsed_us"].is_number());
    assert!(performance["total_elapsed_us"].is_number());
    assert!(performance["store_bytes"].as_u64().unwrap() > 0);
}

#[test]
fn identical_clones_install_private_stores_from_one_verified_host_cache_entry() {
    let (temporary, repo) = fixture();
    let cache = temporary.path().join("host-cache");
    let planned = plan(&repo);
    let digest = planned["plan_sha256"].as_str().unwrap();
    let refreshed: Value = serde_json::from_str(&success(run_with_cache(
        &repo,
        &cache,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            digest,
            "--json",
        ],
    )))
    .unwrap();
    assert_eq!(refreshed["cache"]["status"], "miss_stored");
    let cache_key = refreshed["cache"]["key_sha256"]
        .as_str()
        .unwrap()
        .to_string();
    commit_all(&repo, "commit graph");

    let clone = temporary.path().join("clone");
    let output = Command::new("git")
        .args(["clone", "-q"])
        .arg(&repo)
        .arg(&clone)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git clone: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let materialized: Value = serde_json::from_str(&success(run_with_cache(
        &clone,
        &cache,
        &["graph", "materialize", "--repo", ".", "--json"],
    )))
    .unwrap();
    assert_eq!(materialized["cache"]["status"], "hit");
    assert_eq!(materialized["cache"]["key_sha256"], cache_key);
    assert_eq!(
        materialized["source_head"],
        git(&clone, &["rev-parse", "HEAD"])
    );

    let original_store = repo.join(".aethyme/graph_store.redb");
    let cloned_store = clone.join(".aethyme/graph_store.redb");
    assert!(original_store.is_file() && cloned_store.is_file());
    let overview = success(run(&clone, &["graph", "overview", ".", "--json-output"]));
    assert!(
        !overview.contains(&repo.display().to_string()),
        "cached data must not retain the producer worktree path: {overview}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_ne!(
            fs::metadata(original_store).unwrap().ino(),
            fs::metadata(cloned_store).unwrap().ino(),
            "worktrees must never share one writable redb inode"
        );
    }
}

#[test]
fn disabled_status_is_a_cheap_healthy_no_op() {
    let (_temporary, repo) = fixture();
    fs::write(
        repo.join(".aethyme/config.toml"),
        "[graph]\nauthority='disabled'\n",
    )
    .unwrap();
    commit_all(&repo, "disable graph");

    let status: Value = serde_json::from_str(&success(run(
        &repo,
        &["graph", "status", "--repo", ".", "--json"],
    )))
    .unwrap();
    assert_eq!(status["compatibility"], "authority_disabled");
    assert_eq!(
        status["question_capabilities"]["by_language"],
        serde_json::json!({})
    );
    assert_eq!(
        status["question_capabilities"]["majority_has_observed_question"],
        false
    );
    assert_eq!(
        status["question_capabilities"]["grants_ci_selection_authority"],
        false
    );
    assert_eq!(status["transport_healthy"], true);
    assert_eq!(status["healthy"], true);
    assert_eq!(status["action_required"], false);
    assert_eq!(status["refresh_plan_required"], false);
    assert_eq!(status["blockers"], serde_json::json!([]));
    assert_eq!(status["fragments"]["status"], "disabled");
    assert_eq!(status["derived_store"]["status"], "disabled");
    assert_eq!(status["derived_store"]["action"], "none");
    assert_eq!(status["work"]["disposable_clones"], 0);
    assert_eq!(status["work"]["source_index_runs"], 0);
    assert_eq!(
        status["performance"]["fragment_validation"]["bytes_read"],
        0
    );
    assert_eq!(status["performance"]["source_indexing"]["bytes_read"], 0);
    let next = status["next_action"].as_str().unwrap();
    for detail in [
        "no action is required",
        "Committed graph coverage is unavailable",
        "source search may still help",
        "reported source HEAD",
        "writes graph policy and an engine pin",
        "indexes a disposable clone",
    ] {
        assert!(next.contains(detail), "missing {detail}: {next}");
    }
}

#[test]
fn materialize_refuses_disabled_or_stale_committed_graph_authority() {
    let (_temporary, repo) = fixture();
    fs::write(
        repo.join(".aethyme/config.toml"),
        "[graph]\nauthority='disabled'\n",
    )
    .unwrap();
    commit_all(&repo, "disable graph");
    let disabled = run(&repo, &["graph", "materialize", "--repo", "."]);
    assert!(!disabled.status.success());
    assert!(
        String::from_utf8_lossy(&disabled.stderr)
            .contains("requires compatible committed graph authority")
    );

    fs::write(
        repo.join(".aethyme/config.toml"),
        "[graph]\nauthority='committed_fragments'\nrepository='fixture'\n",
    )
    .unwrap();
    commit_all(&repo, "restore graph authority");
    let stale = run(&repo, &["graph", "materialize", "--repo", "."]);
    assert!(!stale.status.success());
    assert!(
        String::from_utf8_lossy(&stale.stderr)
            .contains("committed graph fragments do not match committed HEAD")
    );
}

#[test]
fn materialize_refuses_exact_head_drift_without_cloning_or_indexing() {
    let (_temporary, repo) = fixture();
    let planned = plan(&repo);
    success(run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            planned["plan_sha256"].as_str().unwrap(),
        ],
    ));
    commit_all(&repo, "commit graph");
    fs::write(repo.join("app.py"), "def answer():\n    return 2\n").unwrap();
    commit_all(&repo, "change source without graph");

    let status: Value = serde_json::from_str(&success(run(
        &repo,
        &["graph", "status", "--repo", ".", "--json"],
    )))
    .unwrap();
    assert_eq!(status["fragments"]["status"], "stale");
    assert_eq!(status["refresh_plan_required"], true);
    assert_eq!(status["work"]["disposable_clones"], 0);
    assert_eq!(status["work"]["source_index_runs"], 0);
    assert!(
        status["diagnosis"]
            .as_str()
            .unwrap()
            .contains("exact source tree")
    );

    let materialize = run(&repo, &["graph", "materialize", "--repo", "."]);
    assert!(!materialize.status.success());
    assert!(
        String::from_utf8_lossy(&materialize.stderr)
            .contains("committed graph fragments do not match committed HEAD")
    );
}

#[test]
fn explore_returns_structured_degradation_when_the_opt_in_store_is_missing() {
    let (temporary, repo) = fixture();
    let response: Value = serde_json::from_str(&success(run(
        &repo,
        &[
            "explore",
            "--repo",
            ".",
            "--request",
            "locate the answer function",
            "--format",
            "answer-json",
            "--show-observability",
            "--use-graph",
        ],
    )))
    .unwrap();
    assert_eq!(response["status"], "degraded");
    // Graph-free answer promotion is off: the exact-symbol rule still holds
    // and is reported in observability, but the hit stays navigation.
    assert_eq!(response["safe_to_use_as_answer"], false);
    assert_eq!(response["safe_to_use_as_navigation"], true);
    assert_eq!(response["answer"], serde_json::json!([]));
    assert!(
        response["navigation_hints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|hint| hint["path"] == "app.py" && hint["evidence"]["graph_available"] == false)
    );
    assert_eq!(
        response["observability"]["source_fallback"]["answer_safety"]["rule"],
        "exact_symbol_definition"
    );
    assert!(!repo.join(".aethyme/graph_store.redb").exists());
    let saved = temporary.path().join("explore.json");
    fs::write(&saved, serde_json::to_vec(&response).unwrap()).unwrap();
    let verified: Value = serde_json::from_str(&success(run(
        &repo,
        &[
            "verify-targets",
            "--repo",
            ".",
            "--from",
            saved.to_str().unwrap(),
            "--max-targets",
            "2",
            "--max-lines",
            "20",
        ],
    )))
    .unwrap();
    assert!(
        verified["targets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|target| target["path"] == "app.py")
    );
    assert_eq!(
        response["degraded_reasons"],
        serde_json::json!(["graph_store_missing"])
    );
    assert_eq!(
        response["observability"]["graph_store"]["status"],
        "missing"
    );
    assert!(
        !serde_json::to_string(&response)
            .unwrap()
            .contains(repo.to_string_lossy().as_ref())
    );
    assert!(
        response["next_actions"][0]
            .as_str()
            .unwrap()
            .contains("aethyme graph materialize --repo .")
    );
}

#[test]
fn explore_degradation_uses_the_typed_graph_policy() {
    let (_temporary, repo) = fixture();
    fs::write(
        repo.join(".aethyme/config.toml"),
        "[graph]\nauthority  =  \"committed_fragments\"\nrepository = \"fixture\"\n",
    )
    .unwrap();
    commit_all(&repo, "format graph policy differently");

    let response: Value = serde_json::from_str(&success(run(
        &repo,
        &[
            "explore",
            "--repo",
            ".",
            "--request",
            "locate the answer function",
            "--format",
            "answer-json",
            "--show-observability",
            "--use-graph",
        ],
    )))
    .unwrap();
    assert!(
        response["next_actions"][0]
            .as_str()
            .unwrap()
            .contains("aethyme graph materialize")
    );
}

#[test]
fn explore_degradation_keeps_graph_enrollment_optional() {
    let temporary = tempfile::tempdir().unwrap();
    let repo = temporary.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("README.md"), "fixture\n").unwrap();
    commit_all(&repo, "fixture");

    let response: Value = serde_json::from_str(&success(run(
        &repo,
        &[
            "explore",
            "--repo",
            ".",
            "--request",
            "orient me",
            "--format",
            "answer-json",
            "--use-graph",
        ],
    )))
    .unwrap();
    assert_eq!(response["status"], "degraded");
    assert!(
        response["next_actions"][0]
            .as_str()
            .unwrap()
            .contains("Graph support is optional")
    );
    assert!(
        response["next_actions"][0]
            .as_str()
            .unwrap()
            .contains("--with-graph")
    );
}

#[test]
fn wrong_pin_and_dirty_overlap_are_explicit_blockers() {
    let (_temporary, repo) = fixture();
    fs::write(repo.join(".aethyme/engine-version"), "0.0.0\n").unwrap();
    commit_all(&repo, "wrong pin");
    let incompatible = plan(&repo);
    assert_eq!(incompatible["compatibility"], "version_mismatch");
    assert_eq!(incompatible["safe_to_execute"], false);
    assert!(
        incompatible["blockers"][0]
            .as_str()
            .unwrap()
            .contains("signed compatible release")
    );

    fs::write(
        repo.join(".aethyme/engine-version"),
        format!("{}\n", env!("CARGO_PKG_VERSION")),
    )
    .unwrap();
    commit_all(&repo, "restore pin");
    let initial = plan(&repo);
    let digest = initial["plan_sha256"].as_str().unwrap();
    success(run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            digest,
        ],
    ));
    commit_all(&repo, "initial graph");
    fs::write(repo.join("app.py"), "def answer():\n    return 2\n").unwrap();
    commit_all(&repo, "source change");
    fs::write(repo.join(".aethyme/graph/app.py.bin"), b"corrupted").unwrap();
    let blocked = plan(&repo);
    assert_eq!(blocked["safe_to_execute"], false);
    assert_eq!(
        blocked["overlapping_dirty_paths"],
        serde_json::json!([".aethyme/graph/app.py.bin"])
    );
}

#[test]
fn disjoint_dirty_work_is_not_an_input_and_does_not_block() {
    let (_temporary, repo) = fixture();
    fs::write(
        repo.join("local-notes.txt"),
        "not an input to committed HEAD\n",
    )
    .unwrap();
    let planned = plan(&repo);
    assert_eq!(planned["safe_to_execute"], true);
    assert_eq!(
        planned["disjoint_dirty_paths"],
        serde_json::json!(["local-notes.txt"])
    );
}

#[test]
fn execute_refuses_when_committed_head_moves_after_review() {
    let (_temporary, repo) = fixture();
    let planned = plan(&repo);
    let digest = planned["plan_sha256"].as_str().unwrap();
    fs::write(repo.join("added.py"), "def later():\n    return 2\n").unwrap();
    commit_all(&repo, "move head");

    let refused = run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            digest,
        ],
    );
    assert!(!refused.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(output.contains("state changed after review"), "{output}");
    assert!(!repo.join(".aethyme/graph_store.redb").exists());
}

#[test]
fn committed_corrupt_fragments_are_repaired_from_committed_source() {
    let (_temporary, repo) = fixture();
    fs::create_dir_all(repo.join(".aethyme/graph")).unwrap();
    fs::write(repo.join(".aethyme/graph/app.py.bin"), b"corrupted").unwrap();
    commit_all(&repo, "corrupt graph fragment");

    let planned = plan(&repo);
    assert_eq!(planned["safe_to_execute"], true);
    assert!(planned["changes"].as_array().unwrap().iter().any(|change| {
        change["path"] == ".aethyme/graph/app.py.bin" && change["action"] == "update"
    }));
    let digest = planned["plan_sha256"].as_str().unwrap();
    success(run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            digest,
        ],
    ));
    assert_ne!(
        fs::read(repo.join(".aethyme/graph/app.py.bin")).unwrap(),
        b"corrupted"
    );
}

#[test]
fn active_sessions_block_shared_fragment_writes() {
    let (_temporary, repo) = fixture();
    let mut broker = aethyme_broker::Broker::open(&repo).unwrap();

    // The session that owns the checkout being refreshed is the one *asking*
    // for the refresh, so it is not concurrency. Counting it made the blocker
    // unsatisfiable for a solo agent: the only way to clear it was closing your
    // own session, and that close moves the ownership baseline and drops the
    // session's pending commits (#294). This previously adopted `repo` itself,
    // which was the cheapest way to obtain an active session rather than a
    // statement that the owner must block.
    let owner = broker.adopt(&repo, Some("owns this checkout")).unwrap();
    let planned = plan(&repo);
    assert!(
        planned["active_sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|session| session["session_id"] != owner.id),
        "the session owning this checkout must not block its own refresh"
    );

    // The invariant this test is named for: a session working *elsewhere* is
    // invisible from here, so its concurrency is exactly what must block.
    let elsewhere = repo.join("other-worktree");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            elsewhere.to_str().unwrap(),
            "-b",
            "other",
        ],
    );
    let other = broker
        .adopt(&elsewhere, Some("a different checkout"))
        .unwrap();

    let planned = plan(&repo);
    assert_eq!(planned["safe_to_execute"], false);
    assert_eq!(planned["active_sessions"][0]["session_id"], other.id);
    assert!(
        planned["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| blocker.as_str().unwrap().contains("sessions are live"))
    );
}

#[test]
fn interrupted_apply_is_completed_only_by_explicit_digest_recovery() {
    let (_temporary, repo) = fixture();
    let planned = plan(&repo);
    let digest = planned["plan_sha256"].as_str().unwrap();
    let interrupted = Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .args([
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            digest,
        ])
        .current_dir(&repo)
        .env("AETHYME_TEST_GRAPH_REFRESH_CRASH_AFTER_FILES", "1")
        .output()
        .unwrap();
    assert!(!interrupted.status.success());
    assert!(!repo.join(".aethyme/graph_store.redb").exists());

    success(run(
        &repo,
        &[
            "graph", "refresh", "recover", "--repo", ".", "--plan", digest,
        ],
    ));
    assert!(repo.join(".aethyme/graph/app.py.bin").is_file());
    assert!(repo.join(".aethyme/graph_store.redb").is_file());
}

#[cfg(unix)]
#[test]
fn symlinked_graph_output_is_refused_without_writing_through_it() {
    use std::os::unix::fs::symlink;

    let (_temporary, repo) = fixture();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), repo.join(".aethyme/graph")).unwrap();
    let planned = plan(&repo);
    assert_eq!(planned["safe_to_execute"], false);
    assert!(
        planned["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| blocker.as_str().unwrap().contains("symlink"))
    );
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

/// `graph impact --diff` takes `git diff --name-only` output (or JSON), not a
/// patch.
fn impact_diff(repo: &Path) -> PathBuf {
    let diff = repo.join("change.diff");
    fs::write(&diff, "app.py\n").unwrap();
    diff
}

fn impact(repo: &Path) -> Output {
    let diff = impact_diff(repo);
    run(
        repo,
        &[
            "graph",
            "impact",
            "--repo",
            ".",
            "--revision",
            "HEAD",
            "--diff",
            diff.to_str().unwrap(),
            "--json",
        ],
    )
}

/// `graph impact` is a read-only report: in a repository with no broker it
/// must neither fail nor create `broker.db` to answer.
#[test]
fn graph_impact_without_a_broker_succeeds_and_creates_no_broker_database() {
    let (_temporary, repo) = fixture();
    let report: Value = serde_json::from_str(&success(impact(&repo))).unwrap();
    assert!(report["status"].is_string(), "{report}");
    assert_eq!(report["request"]["changed_files"], 1, "{report}");
    assert!(!repo.join(".aethyme/broker.db").exists());
}

/// Where a broker already exists, the evaluation is still recorded in its
/// append-only event log, as before the command became read-only.
#[test]
fn graph_impact_with_a_broker_records_its_evaluation_event() {
    let (_temporary, repo) = fixture();
    success(run(&repo, &["broker", "status", "--full", "--json"]));
    assert!(repo.join(".aethyme/broker.db").is_file());
    success(impact(&repo));
    // `events --json` prints one event object per line.
    let events = success(run(
        &repo,
        &[
            "broker",
            "advanced",
            "events",
            "--kind",
            "graph.impact_evaluated",
            "--json",
        ],
    ));
    let recorded = events
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|event| event["kind"] == "graph.impact_evaluated")
        .count();
    assert_eq!(recorded, 1, "{events}");
}

/// Use persisted producer output, materialization and the real CLI rather than
/// constructing a passing documentation capability report by hand.
#[test]
fn documentation_impact_consumes_produced_links_and_withholds_stale_results() {
    let (_temporary, repo) = fixture();
    fs::write(
        repo.join("README.md"),
        "# Answer\n\nUse `answer()`; see [implementation](app.py#answer).\n",
    )
    .unwrap();
    commit_all(&repo, "document the answer");
    let planned = plan(&repo);
    success(run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            planned["plan_sha256"].as_str().unwrap(),
        ],
    ));
    let diff = impact_diff(&repo);
    let query = |revision| {
        run(
            &repo,
            &[
                "graph",
                "impact",
                "--repo",
                ".",
                "--revision",
                revision,
                "--diff",
                diff.to_str().unwrap(),
                "--mode",
                "documents",
                "--json",
            ],
        )
    };
    let report: Value = serde_json::from_str(&success(query("HEAD"))).unwrap();
    assert_eq!(report["request"]["mode"], "documents", "{report}");
    assert_eq!(
        report["impact"]["documents"],
        serde_json::json!(["README.md"]),
        "{report}"
    );
    assert!(
        matches!(report["status"].as_str(), Some("complete" | "partial")),
        "{report}"
    );
    assert_eq!(report["impact"]["callers"], serde_json::json!([]));
    assert_eq!(report["impact"]["importers"], serde_json::json!([]));
    let stale: Value = serde_json::from_str(&success(query("HEAD~1"))).unwrap();
    assert_eq!(stale["status"], "stale", "{stale}");
    assert_eq!(stale["impact"]["documents"], serde_json::json!([]));
    assert!(!repo.join(".aethyme/broker.db").exists());
}

#[test]
fn import_impact_consumes_produced_symbol_targets_across_two_files() {
    let (temporary, repo) = fixture();
    fs::create_dir(repo.join("src")).unwrap();
    for (path, source) in [
        ("src/core.rs", "pub fn helper() -> u32 { 1 }\n"),
        (
            "src/adapter.rs",
            "use crate::core::helper;\npub fn adapt() -> u32 { helper() }\n",
        ),
        (
            "src/service.rs",
            "use crate::adapter::adapt;\npub fn serve() -> u32 { adapt() }\n",
        ),
    ] {
        fs::write(repo.join(path), source).unwrap();
    }
    commit_all(&repo, "add real named Rust imports");
    let planned = plan(&repo);
    success(run(
        &repo,
        &[
            "graph",
            "refresh",
            "execute",
            "--repo",
            ".",
            "--confirm",
            planned["plan_sha256"].as_str().unwrap(),
        ],
    ));
    let diff = temporary.path().join("changed-paths.txt");
    fs::write(&diff, "src/core.rs\n").unwrap();
    let query = |revision| {
        run(
            &repo,
            &[
                "graph",
                "impact",
                "--repo",
                ".",
                "--revision",
                revision,
                "--diff",
                diff.to_str().unwrap(),
                "--mode",
                "imports",
                "--json",
            ],
        )
    };
    let report: Value = serde_json::from_str(&success(query("HEAD"))).unwrap();
    assert_eq!(report["request"]["mode"], "imports");
    assert_eq!(
        report["impact"]["importers"],
        serde_json::json!(["src/adapter.rs", "src/service.rs"]),
        "{report}"
    );
    assert_eq!(
        report["impact"]["direct"],
        serde_json::json!(["src/adapter.rs"]),
        "{report}"
    );
    assert_eq!(
        report["impact"]["transitive"],
        serde_json::json!(["src/service.rs"]),
        "{report}"
    );
    assert!(
        matches!(report["status"].as_str(), Some("complete" | "partial")),
        "{report}"
    );
    let stale: Value = serde_json::from_str(&success(query("HEAD~1"))).unwrap();
    assert_eq!(stale["status"], "stale", "{stale}");
    assert_eq!(stale["impact"]["importers"], serde_json::json!([]));
    assert!(!repo.join(".aethyme/broker.db").exists());
}
