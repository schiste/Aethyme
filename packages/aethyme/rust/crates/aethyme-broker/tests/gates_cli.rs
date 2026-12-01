use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use aethyme_broker::GitRepo;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
mod common;

fn git(repo: &Path, args: &[&str]) {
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
}

fn git_output(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn run(repo: &Path, args: &[&str]) -> Output {
    common::broker_cli_for_fixture(CLI, args, repo)
        .current_dir(repo)
        .output()
        .unwrap()
}

fn run_with_managed_worktree_root(repo: &Path, root: &Path, args: &[&str]) -> Output {
    common::broker_cli_for_fixture(CLI, args, repo)
        .current_dir(repo)
        .env("AETHYME_BROKER_OPEN_WORKTREE_ROOT", root)
        .output()
        .unwrap()
}

fn run_with_stdin(repo: &Path, args: &[&str], input: &str) -> Output {
    let mut child = common::broker_cli_for_fixture(CLI, args, repo)
        .current_dir(repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn fixture() -> common::FixtureRepository {
    let tmp = common::FixtureRepository::new();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
    std::fs::write(tmp.path().join("tracked.txt"), "first\n").unwrap();
    std::fs::write(
        tmp.path().join(".gitignore"),
        "gate-runs.txt\nsubmit-runs.txt\n.aethyme/broker.db*\n.aethyme/logs/\n.aethyme/run/\n.aethyme/worktrees/\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname = \"provenance\"\ncommand = \"echo gate-output; echo run >> gate-runs.txt\"\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/config.toml"),
        "[graph]\nauthority='disabled'\n",
    )
    .unwrap();
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "fixture"]);
    tmp
}

#[test]
fn affected_gates_json_stays_an_array_and_timings_are_opt_in() {
    let tmp = fixture();
    let mut broker = common::open_fixture_repository_broker(&tmp).unwrap();
    let session = broker
        .start_worktree("affected gate timings", None)
        .unwrap();
    let worktree = Path::new(&session.worktree_path);
    std::fs::write(worktree.join("tracked.txt"), "second\n").unwrap();
    let session_id = session.id.to_string();
    let affected = |extra: &[&str]| {
        let mut args = vec![
            "advanced",
            "gates",
            "affected",
            "--session",
            &session_id,
            "--json",
        ];
        args.extend_from_slice(extra);
        let output = stdout(run(tmp.path(), &args));
        serde_json::from_str::<serde_json::Value>(&output).unwrap()
    };

    // The established `--json` contract: a bare selection array.
    let selection = affected(&[]);
    let selection = selection.as_array().expect("--json stays an array");
    assert_eq!(selection[0]["gate"], "provenance");

    // `--timings` opts into the object that adds the phase report.
    let report = affected(&["--timings"]);
    assert_eq!(
        report["selected_gates"],
        serde_json::Value::Array(selection.clone())
    );
    assert_eq!(report["phase_budget_ms"], 5_000);
    assert_eq!(report["phase_timings_ms"]["lock_wait"], 0);
    assert!(report["over_budget_phases"].as_array().unwrap().is_empty());
    for phase in ["graph_read", "manifest", "selection", "lock_wait"] {
        assert!(report["phase_timings_ms"][phase].is_u64(), "{report:#}");
    }

    // Both forms record the timing report in the command metric.
    let metrics =
        std::fs::read_to_string(tmp.path().join(".aethyme/logs/command-metrics.jsonl")).unwrap();
    let rows: Vec<serde_json::Value> = metrics
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &serde_json::Value| row["command"] == "gates.affected")
        .collect();
    assert_eq!(rows.len(), 2, "{metrics}");
    for metric in &rows {
        assert_eq!(metric["phase_budget_ms"], 5_000);
        // A zero timing is omitted from a row: absent means 0 ms.
        assert!(
            metric["phase_timings_ms"]["selection"].is_null()
                || metric["phase_timings_ms"]["selection"].is_u64(),
            "{metric:#}"
        );
        // An empty list is omitted from a row.
        assert!(
            metric["over_budget_phases"].is_null() || metric["over_budget_phases"].is_array(),
            "{metric:#}"
        );
    }
}

#[test]
fn exact_gate_scope_manifest_is_redacted_deterministic_and_selector_complete() {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
    std::fs::create_dir_all(tmp.path().join("backend")).unwrap();
    std::fs::write(tmp.path().join("backend/old.rs"), "old\n").unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        r#"
[[gate]]
name = "backend"
command = "SECRET_TOKEN=hidden /private/operator/backend-test"
cost = 2
triggers = ["backend/**"]

[[gate]]
name = "frontend"
command = "frontend-test"
cost = 1
triggers = ["frontend/**"]

[[gate]]
name = "always"
command = "true"
cost = 0
"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/config.toml"),
        "[graph]\nauthority='committed_fragments'\nrepository='fixture'\n",
    )
    .unwrap();
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "base"]);
    let base = git_output(tmp.path(), &["rev-parse", "HEAD"]);

    std::fs::create_dir_all(tmp.path().join("frontend")).unwrap();
    git(tmp.path(), &["mv", "backend/old.rs", "frontend/moved.rs"]);
    std::fs::create_dir_all(tmp.path().join("assets")).unwrap();
    std::fs::write(tmp.path().join("assets/blob.bin"), [0_u8, 159, 146, 150]).unwrap();
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "rename and binary"]);
    let head = git_output(tmp.path(), &["rev-parse", "HEAD"]);

    // Incidental checkout policy is not an input when an exact head is named.
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname='dirty-only'\ncommand='DIRTY_SECRET'\n",
    )
    .unwrap();

    let manifest = stdout(run(
        tmp.path(),
        &["advanced", "gates", "manifest", "--head", &head, "--json"],
    ));
    let repeated = stdout(run(
        tmp.path(),
        &["advanced", "gates", "manifest", "--head", &head, "--json"],
    ));
    assert_eq!(manifest, repeated);
    assert!(!manifest.contains("SECRET_TOKEN"), "{manifest}");
    assert!(!manifest.contains("/private/operator"), "{manifest}");
    assert!(!manifest.contains("DIRTY_SECRET"), "{manifest}");
    assert!(
        !manifest.contains(&tmp.path().display().to_string()),
        "{manifest}"
    );
    let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    assert_eq!(manifest["policy_head_sha"], head);
    assert_eq!(manifest["manifest"]["schema_version"], 3);
    assert_eq!(manifest["manifest"]["semantic_advice"]["enforced"], false);
    assert_eq!(manifest["manifest"]["graph_integrity"]["enforced"], true);
    assert_eq!(
        manifest["manifest"]["graph_integrity"]["repository"],
        "fixture"
    );
    assert_eq!(
        manifest["manifest"]["graph_integrity"]["policy_sha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(
        manifest["manifest"]["gates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|gate| gate["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["always", "frontend", "backend"]
    );

    let scope = stdout(run(
        tmp.path(),
        &[
            "advanced", "gates", "scope", "--base", &base, "--head", &head, "--json",
        ],
    ));
    assert!(
        !scope.contains(&tmp.path().display().to_string()),
        "{scope}"
    );
    let scope: serde_json::Value = serde_json::from_str(&scope).unwrap();
    assert_eq!(scope["base_sha"], base);
    assert_eq!(scope["head_sha"], head);
    assert_eq!(scope["graph_integrity"]["enforced"], true);
    assert_eq!(
        scope["changed_paths"],
        serde_json::json!(["assets/blob.bin", "backend/old.rs", "frontend/moved.rs"])
    );
    assert_eq!(
        scope["selected_gates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|gate| gate["gate"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["always", "frontend", "backend"]
    );
    assert_eq!(scope["semantic_suggestions_enforced"], false);
    assert_eq!(scope["semantic_suggestions_included"], false);

    git(tmp.path(), &["commit", "--allow-empty", "-qm", "empty"]);
    let empty = git_output(tmp.path(), &["rev-parse", "HEAD"]);
    let empty_scope = stdout(run(
        tmp.path(),
        &[
            "advanced", "gates", "scope", "--base", &head, "--head", &empty, "--json",
        ],
    ));
    let empty_scope: serde_json::Value = serde_json::from_str(&empty_scope).unwrap();
    assert_eq!(empty_scope["changed_paths"], serde_json::json!([]));
    assert_eq!(empty_scope["selected_gates"][0]["gate"], "always");

    std::fs::write(tmp.path().join(".aethyme/gates.toml"), "not = [valid").unwrap();
    git(tmp.path(), &["add", ".aethyme/gates.toml"]);
    git(tmp.path(), &["commit", "-qm", "corrupted policy"]);
    let before = git_output(tmp.path(), &["status", "--porcelain=v1"]);
    let corrupted = run(
        tmp.path(),
        &["advanced", "gates", "manifest", "--head", "HEAD", "--json"],
    );
    assert!(!corrupted.status.success());
    assert!(
        json_error::message(&corrupted).contains("gates.toml"),
        "{}",
        json_error::message(&corrupted)
    );
    let missing = run(
        tmp.path(),
        &[
            "advanced",
            "gates",
            "scope",
            "--base",
            "missing-base",
            "--head",
            &head,
            "--json",
        ],
    );
    assert!(!missing.status.success());
    assert!(json_error::message(&missing).contains("cannot resolve base ref"));
    assert_eq!(
        git_output(tmp.path(), &["status", "--porcelain=v1"]),
        before
    );
}

fn tree_hash(repo: &Path) -> String {
    GitRepo::discover(repo)
        .unwrap()
        .working_tree_hash()
        .unwrap()
}

fn run_count(path: &Path) -> usize {
    std::fs::read_to_string(path).unwrap().lines().count()
}

fn bind_fixture_worktree_root(repository: &Path, fixture_owner: &Path) -> PathBuf {
    let mut broker = common::open_fixture_broker(repository, fixture_owner).unwrap();
    let root = broker.worktree_root().to_path_buf();
    let bootstrap = broker
        .start_worktree("fixture worktree-root bootstrap", None)
        .unwrap();
    broker.close(bootstrap.id).unwrap();
    broker.cleanup(bootstrap.id, false).unwrap();
    assert!(root.join(".aethyme-worktree-root.json").is_file());
    root
}

fn submit_verification_case(gates: Option<&str>) -> (serde_json::Value, String) {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
    std::fs::write(tmp.path().join("tracked.txt"), "base\n").unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/config.toml"),
        "[promote]\nmode = 'manual'\n",
    )
    .unwrap();
    if let Some(gates) = gates {
        std::fs::write(tmp.path().join(".aethyme/gates.toml"), gates).unwrap();
    }
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "fixture"]);

    let worktree_owner = tempfile::tempdir().unwrap();
    let root = bind_fixture_worktree_root(tmp.path(), worktree_owner.path());
    let worktree = root.join("submit");
    git(
        tmp.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/submit",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let adopted = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["start", "--adopt", "--task", "gate evidence", "--json"],
    ));
    let adopted: serde_json::Value = serde_json::from_str(&adopted).unwrap();
    let session = adopted["id"].as_i64().unwrap().to_string();
    std::fs::create_dir_all(worktree.join("scripts")).unwrap();
    std::fs::write(worktree.join("scripts/check.sh"), "true\n").unwrap();
    git(&worktree, &["add", "scripts/check.sh"]);
    git(&worktree, &["commit", "-qm", "add script"]);

    let json = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session, "--json"],
    ));
    let json = serde_json::from_str(&json).unwrap();
    let text = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session],
    ));
    (json, text)
}

#[test]
fn submit_distinguishes_missing_unmatched_and_passing_gate_evidence() {
    let (missing, missing_text) = submit_verification_case(None);
    assert_eq!(
        missing["submission_plan"]["merged_tree_paths"],
        serde_json::json!(["scripts/check.sh"])
    );
    assert!(missing_text.contains("session-owned commits: 1"));
    assert!(missing_text.contains("inherited baseline history (not replayed): 0"));
    assert!(missing_text.contains("merged-tree delta: 1 file(s)"));
    assert!(missing_text.contains("scripts/check.sh"));
    assert_eq!(missing["gate_verification"]["status"], "no_configuration");
    assert_eq!(missing["gate_verification"]["selected_gates"], 0);
    assert!(missing_text.contains("no .aethyme/gates.toml"));
    assert!(missing_text.contains("conflict-checked"));
    assert!(!missing_text.contains("→ verified"));

    let (unmatched, unmatched_text) = submit_verification_case(Some(
        "[[gate]]\nname = 'rust-only'\ncommand = 'true'\ntriggers = ['src/**/*.rs']\n",
    ));
    assert_eq!(
        unmatched["gate_verification"]["status"],
        "no_gates_triggered"
    );
    assert_eq!(unmatched["gate_verification"]["configured_gates"], 1);
    assert_eq!(unmatched["gate_verification"]["selected_gates"], 0);
    assert!(unmatched_text.contains("no gate matched this diff"));
    assert!(unmatched_text.contains("conflict-checked"));
    assert!(!unmatched_text.contains("→ verified"));

    let (passed, passed_text) = submit_verification_case(Some(
        "[[gate]]\nname = 'shell'\ncommand = 'true'\ntriggers = ['scripts/*.sh']\n",
    ));
    assert_eq!(passed["gate_verification"]["status"], "passed");
    assert_eq!(passed["gate_verification"]["selected_gates"], 1);
    assert!(passed_text.contains("1 selected gate(s) passed"));
    assert!(passed_text.contains("→ verified"));
}

#[test]
fn sparse_gate_checkout_refuses_cached_and_uncached_cli_runs() {
    let tmp = fixture();
    let marker = tmp.path().join("gate-runs.txt");
    stdout(run(tmp.path(), &["advanced", "gates", "run", "--all"]));
    assert_eq!(run_count(&marker), 1);
    std::fs::remove_file(&marker).unwrap();
    git(
        tmp.path(),
        &["update-index", "--skip-worktree", "tracked.txt"],
    );
    std::fs::remove_file(tmp.path().join("tracked.txt")).unwrap();

    for args in [
        vec!["advanced", "gates", "run", "--all"],
        vec!["advanced", "gates", "run", "--all", "--no-cache"],
    ] {
        let output = run(tmp.path(), &args);
        assert!(!output.status.success(), "{output:?}");
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(diagnostic.contains("tracked.txt"), "{output:?}");
        assert!(diagnostic.contains("complete checkout"), "{output:?}");
        assert!(!marker.exists(), "gate ran for an incomplete checkout");
    }
}

#[cfg(unix)]
#[test]
fn gate_cli_waits_for_transient_checkout_lifecycle_claim() {
    let tmp = fixture();
    let runtime = tmp.path().join(".aethyme/run");
    std::fs::create_dir_all(&runtime).unwrap();
    let claim = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(runtime.join("worktree-lifecycle.lock"))
        .unwrap();
    claim.lock().unwrap();
    let mut child = common::broker_cli_for_fixture(
        CLI,
        &["advanced", "gates", "run", "--all", "--no-cache"],
        tmp.path(),
    )
    .current_dir(tmp.path())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let early = child.try_wait().unwrap();
    drop(claim);
    let output = child.wait_with_output().unwrap();
    assert!(
        early.is_none(),
        "gate exited before the claim was released: {output:?}"
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 1);
}

#[test]
fn gate_cli_reports_tree_provenance_for_executed_and_cached_results() {
    let tmp = fixture();
    let first_tree = tree_hash(tmp.path());

    let executed_text = stdout(run(tmp.path(), &["advanced", "gates", "run", "--all"]));
    assert!(executed_text.contains(&format!("(tree {})", &first_tree[..12])));
    assert!(!executed_text.contains("(cached)"));
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 1);

    let cached_json = stdout(run(
        tmp.path(),
        &["advanced", "gates", "run", "--all", "--json"],
    ));
    let cached: serde_json::Value = serde_json::from_str(&cached_json).unwrap();
    assert_eq!(cached[0]["cached"], true);
    assert_eq!(cached[0]["tree_hash"], first_tree);
    assert_eq!(cached[0]["wait_duration_ms"], 0);
    assert!(cached[0]["first_output_ms"].as_i64().is_some());
    assert!(cached[0]["output_bytes"].as_i64().unwrap() > 0);
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 1);

    std::fs::write(tmp.path().join("tracked.txt"), "second\n").unwrap();
    let second_tree = tree_hash(tmp.path());
    assert_ne!(second_tree, first_tree);

    let executed_json = stdout(run(
        tmp.path(),
        &["advanced", "gates", "run", "--all", "--json"],
    ));
    let executed: serde_json::Value = serde_json::from_str(&executed_json).unwrap();
    assert_eq!(executed[0]["cached"], false);
    assert_eq!(executed[0]["tree_hash"], second_tree);
    assert!(executed[0]["wait_duration_ms"].as_i64().is_some());
    assert!(executed[0]["first_output_ms"].as_i64().is_some());
    assert!(executed[0]["output_bytes"].as_i64().unwrap() > 0);
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 2);

    let cached_text = stdout(run(tmp.path(), &["advanced", "gates", "run", "--all"]));
    assert!(cached_text.contains("(cached)"));
    assert!(cached_text.contains(&format!("(tree {})", &second_tree[..12])));
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 2);

    let bypassed_json = stdout(run(
        tmp.path(),
        &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
    ));
    let bypassed: serde_json::Value = serde_json::from_str(&bypassed_json).unwrap();
    assert_eq!(bypassed[0]["cached"], false);
    assert_eq!(bypassed[0]["tree_hash"], second_tree);
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 3);

    let refreshed_json = stdout(run(
        tmp.path(),
        &["advanced", "gates", "run", "--all", "--json"],
    ));
    let refreshed: serde_json::Value = serde_json::from_str(&refreshed_json).unwrap();
    assert_eq!(refreshed[0]["cached"], true);
    assert_eq!(refreshed[0]["tree_hash"], second_tree);
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 3);

    let adopted = stdout(run(
        tmp.path(),
        &["start", "--adopt", "--task", "session gates", "--json"],
    ));
    let session: serde_json::Value = serde_json::from_str(&adopted).unwrap();
    let session_id = session["id"].as_i64().unwrap().to_string();
    let session_bypass = stdout(run(
        tmp.path(),
        &[
            "advanced",
            "gates",
            "run",
            "--session",
            &session_id,
            "--no-cache",
            "--json",
        ],
    ));
    let session_bypass: serde_json::Value = serde_json::from_str(&session_bypass).unwrap();
    assert_eq!(session_bypass[0]["cached"], false);
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 4);

    let session_cached = stdout(run(
        tmp.path(),
        &[
            "advanced",
            "gates",
            "run",
            "--session",
            &session_id,
            "--json",
        ],
    ));
    let session_cached: serde_json::Value = serde_json::from_str(&session_cached).unwrap();
    assert_eq!(session_cached[0]["cached"], true);
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 4);
}

#[test]
fn gate_children_receive_a_disposable_broker_database() {
    let tmp = fixture();
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        r#"[[gate]]
name = "db-isolation"
command = "printf '%s' \"$AETHYME_BROKER_DB\" > gate-broker-db-path.txt"
"#,
    )
    .unwrap();

    stdout(run(
        tmp.path(),
        &["advanced", "gates", "run", "--all", "--no-cache"],
    ));

    let configured_path =
        std::fs::read_to_string(tmp.path().join("gate-broker-db-path.txt")).unwrap();
    assert_ne!(
        std::path::Path::new(configured_path.trim()),
        tmp.path().join(".aethyme/broker.db")
    );
    assert!(configured_path.contains(".aethyme/run/gates/broker-db-"));
    assert!(!Path::new(configured_path.trim()).parent().unwrap().exists());
}

fn shell_path(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}

fn write_gate(repo: &Path, command: &str) {
    std::fs::write(
        repo.join(".aethyme/gates.toml"),
        format!(
            "[[gate]]\nname = 'db-scope'\ncommand = {}\n",
            serde_json::to_string(command).unwrap()
        ),
    )
    .unwrap();
}

fn adopted_json(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn gate_refuses_invalid_inherited_database_scope_before_running_the_command() {
    let repo = fixture();
    write_gate(repo.path(), "touch must-not-run");
    let output = common::broker_cli_for_fixture(
        CLI,
        &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
        repo.path(),
    )
    .current_dir(repo.path())
    .env("AETHYME_GATE_BROKER_DATABASES", "invalid json")
    .env_remove(aethyme_broker::BROKER_DB_ENV)
    .output()
    .unwrap();
    assert!(!repo.path().join("must-not-run").exists());
    assert!(!output.status.success());
    // #361: an unreadable scope is refused where the database is resolved,
    // before this process opens any store -- ignoring it would resolve the
    // checkout's shared database, the fallback the scope exists to stop.
    let error = json_error::message(&output);
    assert!(
        error.contains("AETHYME_GATE_BROKER_DATABASES is set but unreadable"),
        "{error}"
    );
    assert!(!repo.path().join(".aethyme/broker.db").exists());
}

#[test]
fn failed_gate_also_reclaims_its_temporary_database() {
    let repo = fixture();
    write_gate(
        repo.path(),
        "printf '%s' \"$AETHYME_BROKER_DB\" > failed-db-path.txt; exit 1",
    );
    let output = run(
        repo.path(),
        &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
    );
    assert!(!output.status.success());
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result[0]["status"], "fail", "{result}");
    let db = std::fs::read_to_string(repo.path().join("failed-db-path.txt")).unwrap();
    assert!(!db.is_empty());
    assert!(!Path::new(&db).parent().unwrap().exists());
}

#[test]
fn gate_scope_separates_fixtures_and_protects_the_linked_primary() {
    let primary = fixture();
    let first = fixture();
    let second = fixture();
    stdout(run(
        primary.path(),
        &["start", "--adopt", "--task", "live operator", "--json"],
    ));
    let linked = primary.path().join(".aethyme/worktrees/linked");
    std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
    git(
        primary.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/linked",
            linked.to_str().unwrap(),
        ],
    );

    let mut commands = Vec::new();
    for (repo, name) in [
        (linked.as_path(), "protected"),
        (first.path(), "first"),
        (second.path(), "second"),
    ] {
        commands.push(format!(
            "(cd {} && {} start --adopt --allow-main-checkout --short-name {} --task {} --json) > {}",
            shell_path(repo),
            shell_path(Path::new(CLI)),
            name,
            name,
            shell_path(&primary.path().join(format!("{name}.json")))
        ));
    }
    write_gate(primary.path(), &commands.join(" && "));
    let result: serde_json::Value = serde_json::from_str(&stdout(run(
        primary.path(),
        &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
    )))
    .unwrap();
    assert_eq!(result[0]["status"], "pass", "{result}");
    for name in ["protected", "first", "second"] {
        let adopted = adopted_json(&primary.path().join(format!("{name}.json")));
        assert_eq!(adopted["id"], 1, "{name}: {adopted}");
        assert_eq!(adopted["task"], name);
    }
    let live = common::open_fixture_repository_broker(&primary)
        .unwrap()
        .store()
        .live_sessions()
        .unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].task.as_deref(), Some("live operator"));
    for fixture in [&first, &second] {
        let repo = fixture.path();
        assert!(repo.join(aethyme_broker::BROKER_DB_RELPATH).is_file());
        assert_eq!(
            common::open_fixture_repository_broker(fixture)
                .unwrap()
                .store()
                .live_sessions()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn nested_gate_retains_ancestor_database_isolation() {
    let outer = fixture();
    let inner = fixture();
    stdout(run(
        outer.path(),
        &["start", "--adopt", "--task", "live operator", "--json"],
    ));
    let commands: Vec<_> = [(outer.path(), "outer-child"), (inner.path(), "inner-child")]
        .into_iter()
        .map(|(repo, name)| {
            format!(
                "(cd {} && {} start --adopt --allow-main-checkout --short-name {} --task {} --json) > {}",
                shell_path(repo),
                shell_path(Path::new(CLI)),
                name,
                name,
                shell_path(&outer.path().join(format!("{name}.json")))
            )
        })
        .collect();
    write_gate(inner.path(), &commands.join(" && "));
    write_gate(
        outer.path(),
        &format!(
            "cd {} && {} advanced gates run --all --no-cache",
            shell_path(inner.path()),
            shell_path(Path::new(CLI))
        ),
    );
    let result: serde_json::Value = serde_json::from_str(&stdout(run(
        outer.path(),
        &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
    )))
    .unwrap();
    assert_eq!(result[0]["status"], "pass", "{result}");
    for name in ["outer-child", "inner-child"] {
        let adopted = adopted_json(&outer.path().join(format!("{name}.json")));
        assert_eq!(adopted["id"], 1, "{name}: {adopted}");
        assert_eq!(adopted["task"], name);
    }
    let live = common::open_fixture_repository_broker(&outer)
        .unwrap()
        .store()
        .live_sessions()
        .unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].task.as_deref(), Some("live operator"));
    assert!(
        common::open_fixture_repository_broker(&inner)
            .unwrap()
            .store()
            .live_sessions()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn gate_validate_reads_the_invoking_worktree_snapshot() {
    let tmp = fixture();
    let worktree = tmp.path().join(".aethyme/worktrees/validate");
    std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    git(
        tmp.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/validate",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    std::fs::write(
        worktree.join(".aethyme/gates.toml"),
        "[[gate]]\nname='worktree-only'\ncommand='true'\n",
    )
    .unwrap();

    let output = stdout(run(&worktree, &["advanced", "gates", "validate", "--json"]));
    let gates: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(gates[0]["name"], "worktree-only");
}

#[test]
fn pre_push_adapter_proves_the_clean_outgoing_head_and_refuses_drift() {
    let tmp = fixture();
    let head = git_output(tmp.path(), &["rev-parse", "HEAD"]);
    let update = format!(
        "refs/heads/main {head} refs/heads/main {}\n",
        "0".repeat(40)
    );

    let verified = stdout(run_with_stdin(
        tmp.path(),
        &[
            "advanced",
            "gates",
            "pre-push",
            "origin",
            "unused-url",
            "--json",
        ],
        &update,
    ));
    let report: serde_json::Value = serde_json::from_str(&verified).unwrap();
    assert_eq!(report["plan"]["remote"], "origin");
    assert_eq!(report["plan"]["pushed_sha"], head);
    assert_eq!(report["plan"]["updates"].as_array().unwrap().len(), 1);
    assert_eq!(report["gate_outcomes"][0]["status"], "pass");
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 1);

    std::fs::write(tmp.path().join("tracked.txt"), "dirty\n").unwrap();
    let dirty = run_with_stdin(
        tmp.path(),
        &["advanced", "gates", "pre-push", "origin", "unused-url"],
        &update,
    );
    assert!(!dirty.status.success());
    assert!(String::from_utf8_lossy(&dirty.stderr).contains("requires a clean checkout"));
    assert_eq!(run_count(&tmp.path().join("gate-runs.txt")), 1);

    let wrong_tip = format!(
        "refs/heads/main {} refs/heads/main {}\n",
        "a".repeat(40),
        "0".repeat(40)
    );
    let mismatch = run_with_stdin(
        tmp.path(),
        &["advanced", "gates", "pre-push", "origin", "unused-url"],
        &wrong_tip,
    );
    assert!(!mismatch.status.success());
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("is not this checkout's HEAD"));

    let multiple_tips = format!(
        "refs/heads/a {} refs/heads/a {}\nrefs/heads/b {} refs/heads/b {}\n",
        "a".repeat(40),
        "0".repeat(40),
        "b".repeat(40),
        "0".repeat(40),
    );
    let ambiguous = run_with_stdin(
        tmp.path(),
        &["advanced", "gates", "pre-push", "origin", "unused-url"],
        &multiple_tips,
    );
    assert!(!ambiguous.status.success());
    assert!(
        String::from_utf8_lossy(&ambiguous.stderr)
            .contains("cannot prove multiple different local tips")
    );

    let empty = run_with_stdin(
        tmp.path(),
        &["advanced", "gates", "pre-push", "origin", "unused-url"],
        "",
    );
    assert!(!empty.status.success());
    assert!(String::from_utf8_lossy(&empty.stderr).contains("received no ref updates"));

    let deletion = format!("(delete) {} refs/heads/old {head}\n", "0".repeat(40));
    let deleted = stdout(run_with_stdin(
        tmp.path(),
        &[
            "advanced",
            "gates",
            "pre-push",
            "origin",
            "unused-url",
            "--json",
        ],
        &deletion,
    ));
    let report: serde_json::Value = serde_json::from_str(&deleted).unwrap();
    assert!(report["plan"]["pushed_sha"].is_null());
    assert!(report["gate_outcomes"].as_array().unwrap().is_empty());
}

#[test]
fn pre_push_skips_explicit_only_gates_but_all_runs_them() {
    let tmp = fixture();
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname='light'\ncommand='true'\n[[gate]]\nname='build'\ncommand='exit 23'\nexplicit_only=true\n",
    ).unwrap();
    git(tmp.path(), &["add", ".aethyme/gates.toml"]);
    git(tmp.path(), &["commit", "-qm", "configure gate tiers"]);
    let head = git_output(tmp.path(), &["rev-parse", "HEAD"]);
    let update = format!(
        "refs/heads/main {head} refs/heads/main {}\n",
        "0".repeat(40)
    );
    let output = stdout(run_with_stdin(
        tmp.path(),
        &["advanced", "gates", "pre-push", "origin", "--json"],
        &update,
    ));
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    let outcomes = report["gate_outcomes"].as_array().unwrap();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0]["gate"], "light");
    let all = run(tmp.path(), &["advanced", "gates", "run", "--all"]);
    assert!(
        !all.status.success(),
        "full gate run must include failing build gate"
    );
}

#[test]
fn pre_push_failure_names_the_gate_and_prints_its_bounded_output() {
    let tmp = fixture();
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname='schema-check'\ncommand='echo packages/payment/broken.rs; exit 23'\n",
    )
    .unwrap();
    git(tmp.path(), &["add", ".aethyme/gates.toml"]);
    git(tmp.path(), &["commit", "-qm", "configure failing gate"]);
    let head = git_output(tmp.path(), &["rev-parse", "HEAD"]);
    let update = format!(
        "refs/heads/main {head} refs/heads/main {}\n",
        "0".repeat(40)
    );

    let output = run_with_stdin(
        tmp.path(),
        &["advanced", "gates", "pre-push", "origin", "unused-url"],
        &update,
    );
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains("schema-check") && stdout.contains("fail/test_failure"),
        "{stdout}"
    );
    assert!(stderr.contains("gate schema-check output"), "{stderr}");
    assert!(stderr.contains("packages/payment/broken.rs"), "{stderr}");
    assert!(
        stderr.contains("bounded output are shown above"),
        "{stderr}"
    );
}

#[test]
fn submit_cli_reports_an_unchanged_worktree_submission_as_a_noop() {
    let tmp = fixture();
    let root = bind_fixture_worktree_root(tmp.path(), tmp.owner_path());
    let worktree = root.join("noop-submit");
    git(
        tmp.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/noop-submit",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let adopted = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["start", "--adopt", "--task", "inspect only", "--json"],
    ));
    let session: serde_json::Value = serde_json::from_str(&adopted).unwrap();
    let session_id = session["id"].as_i64().unwrap().to_string();

    let json = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session_id, "--json"],
    ));
    let outcome: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(outcome["no_changes"], true);
    assert_eq!(outcome["promoted"], false);
    assert_eq!(outcome["entry"]["status"], "superseded");
    assert_eq!(outcome["gate_outcomes"], serde_json::json!([]));
    assert!(!tmp.path().join("gate-runs.txt").exists());

    let text = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session_id],
    ));
    assert!(text.contains("no pending session-owned content"));
    assert!(text.contains("integration was not moved and no gates ran"));
    assert!(!text.contains("gate wall time"));
}

#[test]
fn submit_rejects_unknown_subcommand_before_state_changes_or_gates() {
    let tmp = fixture();
    let root = bind_fixture_worktree_root(tmp.path(), tmp.owner_path());
    let worktree = root.join("unknown-submit-command");
    git(
        tmp.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/unknown-submit-command",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let adopted = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &[
            "start",
            "--adopt",
            "--task",
            "unknown submit command",
            "--json",
        ],
    ));
    let session: serde_json::Value = serde_json::from_str(&adopted).unwrap();
    let session_id = session["id"].as_i64().unwrap().to_string();
    std::fs::write(worktree.join("tracked.txt"), "pending submission\n").unwrap();
    git(&worktree, &["add", "tracked.txt"]);
    git(&worktree, &["commit", "-qm", "prepare pending submission"]);

    let broker_state = || {
        let mut broker = common::open_fixture_repository_broker(&tmp).unwrap();
        let queue_entries = broker.store().merge_queue().unwrap().len();
        let holder_event = broker
            .store()
            .latest_session_holder_event(session_id.parse().unwrap())
            .unwrap()
            .map(|event| event.id);
        (queue_entries, holder_event)
    };
    let state_before = broker_state();

    // Keep the exact typo that previously fell through to submit. The
    // temporary fixture makes it safe to assert that it cannot run a gate or
    // write a queue entry / holder binding.
    let output = run_with_managed_worktree_root(
        &worktree,
        &root,
        &[
            "submit",
            "status",
            "--session",
            &session_id,
            "--no-cache",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    let error = json_error::message(&output);
    assert!(error.contains("unknown broker submit subcommand \"status\""));
    assert!(error.contains("aethyme broker status --json"));
    assert!(error.contains("aethyme broker advanced queue --json"));
    assert!(!tmp.path().join("gate-runs.txt").exists());
    assert_eq!(broker_state(), state_before);

    // A trailing word after the flags never reaches the surface resolver's
    // first-word check; the dispatcher's positional check must refuse it too.
    let output = run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session_id, "--no-cache", "status"],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("unknown broker submit subcommand \"status\"")
    );
    assert!(!tmp.path().join("gate-runs.txt").exists());
    assert_eq!(broker_state(), state_before);
}

#[test]
fn submit_cli_bypasses_and_then_refreshes_the_merged_tree_cache() {
    let tmp = fixture();
    let counter = tmp.path().join("submit-runs.txt");
    std::fs::write(
        tmp.path().join(".aethyme/config.toml"),
        "[promote]\nmode = \"verify-only\"\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        format!(
            "[[gate]]\nname = \"submit-cache\"\ncommand = \"echo run >> '{}'\"\n",
            counter.display()
        ),
    )
    .unwrap();
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "configure submit gate"]);

    let root = bind_fixture_worktree_root(tmp.path(), tmp.owner_path());
    let worktree = root.join("submit-cache");
    git(
        tmp.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/submit-cache",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let adopted = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["start", "--adopt", "--task", "submit cache", "--json"],
    ));
    let session: serde_json::Value = serde_json::from_str(&adopted).unwrap();
    let session_id = session["id"].as_i64().unwrap().to_string();
    std::fs::write(worktree.join("tracked.txt"), "submitted\n").unwrap();
    git(&worktree, &["add", "tracked.txt"]);
    git(&worktree, &["commit", "-qm", "submitted change"]);

    let first = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session_id, "--json"],
    ));
    let first: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(first["gate_outcomes"][0]["cached"], false);
    assert_eq!(run_count(&counter), 1);

    let cached = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session_id, "--json"],
    ));
    let cached: serde_json::Value = serde_json::from_str(&cached).unwrap();
    assert_eq!(cached["gate_outcomes"][0]["cached"], true);
    assert_eq!(run_count(&counter), 1);

    let bypassed = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session_id, "--no-cache", "--json"],
    ));
    let bypassed: serde_json::Value = serde_json::from_str(&bypassed).unwrap();
    assert_eq!(bypassed["gate_outcomes"][0]["cached"], false);
    assert_eq!(run_count(&counter), 2);

    let refreshed = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session_id, "--json"],
    ));
    let refreshed: serde_json::Value = serde_json::from_str(&refreshed).unwrap();
    assert_eq!(refreshed["gate_outcomes"][0]["cached"], true);
    assert_eq!(run_count(&counter), 2);
}

#[test]
fn early_verification_warms_pinned_submit_without_queueing() {
    let tmp = fixture();
    let repo = tmp.path();
    let origin = tempfile::tempdir().unwrap();
    git(origin.path(), &["init", "--bare", "-qb", "main"]);
    git(
        repo,
        &["remote", "add", "origin", origin.path().to_str().unwrap()],
    );
    std::fs::write(
        repo.join(".aethyme/config.toml"),
        "[promote]\nmode = \"verify-only\"\n",
    )
    .unwrap();
    let started = origin.path().join("early-gate-started");
    let gate_command = format!(
        "if grep -qx 'cancellable candidate' tracked.txt; then touch '{}'; sleep 12; fi",
        started.display(),
    );
    std::fs::write(
        repo.join(".aethyme/gates.toml"),
        format!(
            "[[gate]]\nname = \"provenance\"\ncommand = {}\n",
            serde_json::to_string(&gate_command).unwrap(),
        ),
    )
    .unwrap();
    git(
        repo,
        &["add", ".aethyme/config.toml", ".aethyme/gates.toml"],
    );
    git(repo, &["commit", "-qm", "configure verify-only"]);
    git(repo, &["push", "-qu", "origin", "main"]);
    let base = git_output(repo, &["rev-parse", "origin/main"]);

    let publication = run(repo, &["advance", "--pr", "--preverify", "--json"]);
    let output = String::from_utf8_lossy(&publication.stdout);
    assert_eq!(
        publication.status.code(),
        Some(i32::from(aethyme_broker::exit_status::REFUSED)),
        "stdout={output}\nstderr={}",
        String::from_utf8_lossy(&publication.stderr),
    );
    let refusal: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(refusal["schema"], "aethyme.broker-error/v1");
    assert_eq!(
        refusal["error"]["message"],
        "advance requires a live session in this repository",
    );

    let root = bind_fixture_worktree_root(repo, tmp.owner_path());
    let worktree = root.join("early-cache");
    git(
        repo,
        &[
            "worktree",
            "add",
            "-qb",
            "agent/early-cache",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let run = |args: &[&str]| run_with_managed_worktree_root(&worktree, &root, args);
    let adopted: serde_json::Value = serde_json::from_str(&stdout(run(&[
        "start",
        "--adopt",
        "--task",
        "verify pinned candidate early",
        "--json",
    ])))
    .unwrap();
    let id = adopted["id"].as_i64().unwrap().to_string();
    std::fs::write(worktree.join("tracked.txt"), "cancellable candidate\n").unwrap();
    git(&worktree, &["add", "tracked.txt"]);
    git(&worktree, &["commit", "-qm", "cancellable candidate"]);
    git(&worktree, &["push", "-qu", "origin", "HEAD"]);
    let old_head = git_output(&worktree, &["rev-parse", "HEAD"]);
    let args = [
        "submit",
        "preverify",
        &old_head,
        &base,
        "--session",
        &id,
        "--json",
    ];
    let mut early_worker = common::broker_cli_for_fixture(CLI, &args, &worktree)
        .current_dir(&worktree)
        .env("AETHYME_BROKER_OPEN_WORKTREE_ROOT", &root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !started.is_file()
        && early_worker.try_wait().unwrap().is_none()
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        started.is_file(),
        "the early gate must start before superseding it"
    );
    std::fs::write(worktree.join("tracked.txt"), "published candidate\n").unwrap();
    git(&worktree, &["add", "tracked.txt"]);
    git(&worktree, &["commit", "-qm", "candidate"]);
    let cancelled: serde_json::Value =
        serde_json::from_str(&stdout(early_worker.wait_with_output().unwrap())).unwrap();
    assert_eq!(cancelled["state"], "superseded", "{cancelled}");
    let stopped_gate = &cancelled["gates"][0];
    assert_eq!(stopped_gate["status"], "cancelled", "{cancelled}");
    assert_eq!(stopped_gate["cached"], false, "{cancelled}");
    git(&worktree, &["push", "-qu", "origin", "HEAD"]);
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    let tree = git_output(&worktree, &["rev-parse", "HEAD^{tree}"]);

    let early: serde_json::Value = serde_json::from_str(&stdout(run(&[
        "submit",
        "preverify",
        &head,
        &base,
        "--session",
        &id,
        "--json",
    ])))
    .unwrap();
    assert_eq!(early["state"], "ready", "{early}");
    assert_eq!(early["gates"][0]["tree_hash"], tree, "{early}");
    assert_eq!(early["gates"][0]["cached"], false, "{early}");
    assert!(
        common::open_fixture_repository_broker(&tmp)
            .unwrap()
            .store()
            .merge_queue()
            .unwrap()
            .is_empty()
    );

    let submitted: serde_json::Value =
        serde_json::from_str(&stdout(run(&["submit", "--session", &id, "--json"]))).unwrap();
    assert_eq!(submitted["entry"]["merged_tree"], tree, "{submitted}");
    assert_eq!(submitted["gate_outcomes"][0]["cached"], true, "{submitted}");
    assert_eq!(
        submitted["gate_outcomes"][0]["run_id"],
        early["gates"][0]["run_id"]
    );
}

#[test]
fn session_gate_proof_is_reused_by_unchanged_integration_submission() {
    let tmp = fixture();
    let counter = tmp.path().join("submit-runs.txt");
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        format!(
            "[[gate]]\nname='exact-tree'\ncommand=\"echo run >> '{}'\"\ntriggers=['tracked.txt']\n",
            counter.display()
        ),
    )
    .unwrap();
    git(tmp.path(), &["add", ".aethyme/gates.toml"]);
    git(tmp.path(), &["commit", "-qm", "configure exact-tree gate"]);

    let root = bind_fixture_worktree_root(tmp.path(), tmp.owner_path());
    let worktree = root.join("exact-tree");
    git(
        tmp.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/exact-tree",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let adopted = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["start", "--adopt", "--task", "prove once", "--json"],
    ));
    let session: serde_json::Value = serde_json::from_str(&adopted).unwrap();
    let session_id = session["id"].as_i64().unwrap().to_string();
    std::fs::write(worktree.join("tracked.txt"), "proved\n").unwrap();
    git(&worktree, &["add", "tracked.txt"]);
    git(&worktree, &["commit", "-qm", "change tracked input"]);

    let preflight = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &[
            "advanced",
            "gates",
            "run",
            "--session",
            &session_id,
            "--json",
        ],
    ));
    let preflight: serde_json::Value = serde_json::from_str(&preflight).unwrap();
    assert_eq!(preflight[0]["cached"], false);
    assert_eq!(run_count(&counter), 1);

    let submission = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session_id, "--json"],
    ));
    let submission: serde_json::Value = serde_json::from_str(&submission).unwrap();
    assert_eq!(submission["gate_outcomes"][0]["cached"], true);
    assert_eq!(
        submission["gate_outcomes"][0]["tree_hash"],
        preflight[0]["tree_hash"]
    );
    assert_eq!(run_count(&counter), 1);
}

#[test]
fn independent_repositories_share_gate_host_resources_and_release_them() {
    let first = fixture();
    let second = fixture();
    let state = tempfile::tempdir().unwrap();
    // The gate holds its host bundle until the test has seen the second
    // repository blocked: it sleeps long enough to renew its lease, then waits
    // for this release file (capped at 60 s so a failing test cannot hang).
    // A fixed hold time raced the test on a loaded machine.
    let release = state.path().join("release-first-gate");
    let config = r#"
[[gate]]
name = "host-resources"
command = "test -n \"$AETHYME_RESOURCE_DOCKER_PROJECT\" && test \"$AETHYME_RESOURCE_DATABASE\" = host-test-shared && sleep 6 && { i=0; while [ ! -e 'RELEASE_PATH' ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done; }"
cache = false
resource_ttl_seconds = 15

[[gate.resources]]
key = "docker_project"
kind = "namespace"
prefix = "gate-test"

[[gate.resources]]
key = "database"
kind = "exclusive_key"
name = "host-test-shared"
"#
    .replace("RELEASE_PATH", &release.display().to_string());
    for repo in [first.path(), second.path()] {
        std::fs::write(repo.join(".aethyme/gates.toml"), &config).unwrap();
        git(repo, &["add", ".aethyme/gates.toml"]);
        git(repo, &["commit", "-qm", "configure host resource gate"]);
    }

    let running = common::broker_cli_for_fixture(
        CLI,
        &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
        first.path(),
    )
    .current_dir(first.path())
    .env("AETHYME_HOST_STATE_DIR", state.path())
    .env("AETHYME_HOST_CACHE_DIR", state.path().join("cache"))
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    let db_path = state.path().join("host-resources.db");
    let mut observed = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        if db_path.exists()
            && aethyme_broker::HostResourceCoordinator::open_read_only(&db_path)
                .and_then(|coordinator| coordinator.list(false))
                .is_ok_and(|leases| leases.len() == 1)
        {
            observed = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(observed, "first gate never acquired its host bundle");

    let blocked = common::broker_cli_for_fixture(
        CLI,
        &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
        second.path(),
    )
    .current_dir(second.path())
    .env("AETHYME_HOST_STATE_DIR", state.path())
    .env("AETHYME_HOST_CACHE_DIR", state.path().join("cache"))
    .output()
    .unwrap();
    assert!(!blocked.status.success());
    let blocked_json: serde_json::Value = serde_json::from_slice(&blocked.stdout).unwrap();
    assert_eq!(blocked_json[0]["status"], "error");
    assert_eq!(blocked_json[0]["failure_class"], "resource_contention");
    assert!(blocked_json[0].get("resource_lease").is_none());

    std::fs::write(&release, b"").unwrap();
    let completed = running.wait_with_output().unwrap();
    assert!(
        completed.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&completed.stdout),
        String::from_utf8_lossy(&completed.stderr)
    );
    let completed_json: serde_json::Value = serde_json::from_slice(&completed.stdout).unwrap();
    assert_eq!(completed_json[0]["status"], "pass");
    assert_eq!(
        completed_json[0]["resource_lease"]["allocations"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        completed_json[0]["definition_hash"].as_str().unwrap().len(),
        64
    );
    let initial_expiry = completed_json[0]["resource_lease"]["expires_at"]
        .as_i64()
        .unwrap();
    let inventory = aethyme_broker::HostResourceCoordinator::open_read_only(&db_path)
        .unwrap()
        .list(true)
        .unwrap();
    assert!(
        inventory[0].expires_at > initial_expiry,
        "long-running gate did not renew its host resource lease"
    );
    assert!(
        aethyme_broker::HostResourceCoordinator::open_read_only(&db_path)
            .unwrap()
            .list(false)
            .unwrap()
            .is_empty(),
        "successful gate did not release its host resources"
    );

    let failing_config = config.replace(" && sleep 6", " && false");
    std::fs::write(first.path().join(".aethyme/gates.toml"), failing_config).unwrap();
    let failed = common::broker_cli_for_fixture(
        CLI,
        &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
        first.path(),
    )
    .current_dir(first.path())
    .env("AETHYME_HOST_STATE_DIR", state.path())
    .env("AETHYME_HOST_CACHE_DIR", state.path().join("cache"))
    .output()
    .unwrap();
    assert!(!failed.status.success());
    assert!(
        aethyme_broker::HostResourceCoordinator::open_read_only(&db_path)
            .unwrap()
            .list(false)
            .unwrap()
            .is_empty(),
        "failing gate did not release its host resources"
    );
}

#[test]
fn managed_gate_cache_is_bounded_exported_and_exclusively_leased() {
    let repo = fixture();
    let host_state = tempfile::tempdir().unwrap();
    let host_cache = tempfile::tempdir().unwrap();
    std::fs::write(
        repo.path().join(".aethyme/gates.toml"),
        r#"
[[gate]]
name = "managed-cache"
command = "test -d \"$AETHYME_GATE_CACHE_DIR\" && printf 1234 > \"$AETHYME_GATE_CACHE_DIR/artifact\""
cache = false
resource_wait_seconds = 1

[gate.managed_cache]
key = "fixture"
max_bytes = 3
"#,
    )
    .unwrap();

    let run = || {
        common::broker_cli_for_fixture(
            CLI,
            &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
            repo.path(),
        )
        .current_dir(repo.path())
        .env("AETHYME_HOST_STATE_DIR", host_state.path())
        .env("AETHYME_HOST_CACHE_DIR", host_cache.path())
        .output()
        .unwrap()
    };
    let first = run();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first[0]["managed_cache"]["bytes_before"], 0);
    assert_eq!(first[0]["managed_cache"]["bytes_after"], 4);
    assert_eq!(first[0]["managed_cache"]["rotated_before_run"], false);
    assert_eq!(
        first[0]["resource_lease"]["allocations"][0]["kind"],
        "exclusive_key"
    );

    let second = run();
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let second: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(second[0]["managed_cache"]["bytes_before"], 4);
    assert_eq!(second[0]["managed_cache"]["bytes_after"], 4);
    assert_eq!(second[0]["managed_cache"]["rotated_before_run"], true);
}

/// Issue #391: two worktrees whose workspace member differs, gated one after
/// the other through one managed cache key. Cargo judges a workspace member
/// fresh by source mtime, not content, and the member's artifact names do
/// not depend on the worktree, so without the broker's refresh the second
/// gate ran the first worktree's library and recorded that as its own
/// verdict. Each tree carries the marker its own library prints; the gate
/// fails unless the binary it ran prints this tree's marker.
#[test]
fn managed_cache_gates_execute_their_own_workspace_member_sources() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path().join("main");
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(
        root.join(".gitignore"),
        ".aethyme/broker.db*\n.aethyme/logs/\n.aethyme/run/\n.aethyme/worktrees/\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[graph]\nauthority='disabled'\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".aethyme/gates.toml"),
        r#"
[[gate]]
name = "own-sources"
command = 'export CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$AETHYME_GATE_CACHE_DIR" && ran="$(cargo run --offline --quiet -p marker-app)" && echo "ran $ran, tree expects $(cat expected.txt)" && test "$ran" = "$(cat expected.txt)"'
cache = false
timeout_seconds = 600
resource_wait_seconds = 60

[gate.managed_cache]
key = "fixture"
max_bytes = 4294967296
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"marker-lib\", \"marker-app\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    for (name, manifest_tail) in [
        ("marker-lib", ""),
        (
            "marker-app",
            "\n[dependencies]\nmarker-lib = { path = \"../marker-lib\" }\n",
        ),
    ] {
        std::fs::create_dir_all(root.join(name).join("src")).unwrap();
        std::fs::write(
            root.join(name).join("Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{manifest_tail}"
            ),
        )
        .unwrap();
    }
    std::fs::write(
        root.join("marker-app/src/main.rs"),
        "fn main() { println!(\"{}\", marker_lib::marker()); }\n",
    )
    .unwrap();
    let set_marker = |tree: &Path, marker: &str| {
        std::fs::write(
            tree.join("marker-lib/src/lib.rs"),
            format!("pub fn marker() -> &'static str {{ \"{marker}\" }}\n"),
        )
        .unwrap();
        std::fs::write(tree.join("expected.txt"), format!("{marker}\n")).unwrap();
    };
    set_marker(&root, "base");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    let second = repo.path().join("second");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "second",
            second.to_str().unwrap(),
        ],
    );
    // Both trees are written before either gate builds, as they are when
    // two sessions queue behind one cache lease: the second tree's sources
    // are then older than the first tree's artifacts.
    set_marker(&root, "tree-one");
    git(&root, &["commit", "-qam", "tree one"]);
    set_marker(&second, "tree-two");
    git(&second, &["commit", "-qam", "tree two"]);

    let host_state = tempfile::tempdir().unwrap();
    let host_cache = tempfile::tempdir().unwrap();
    let gate = |tree: &Path| {
        let output = common::broker_cli_for_fixture(
            CLI,
            &["advanced", "gates", "run", "--all", "--no-cache", "--json"],
            tree,
        )
        .current_dir(tree)
        .env("AETHYME_HOST_STATE_DIR", host_state.path())
        .env("AETHYME_HOST_CACHE_DIR", host_cache.path())
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .unwrap();
        let outcomes: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
                panic!(
                    "{error}: stdout={} stderr={}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                )
            });
        let log = outcomes[0]["log_path"]
            .as_str()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_default();
        (outcomes, log)
    };

    let (first, first_log) = gate(&root);
    assert_eq!(first[0]["status"], "pass", "{first}\n{first_log}");
    let (second_run, second_log) = gate(&second);
    assert_eq!(
        second_run[0]["status"], "pass",
        "the second tree's gate executed artifacts built from another tree: \
         {second_run}\n{second_log}"
    );
    assert!(
        second_log.contains("ran tree-two"),
        "gate log does not show the second tree's own library: {second_log}"
    );
    // At least every tracked file of the tree under test was refreshed: the
    // three manifests, both sources, expected.txt, .gitignore and the two
    // .aethyme config files. Untracked, non-ignored files count too.
    let refreshed = second_run[0]["managed_cache"]["sources_refreshed"]
        .as_u64()
        .unwrap_or_default();
    assert!(refreshed >= 9, "{second_run}");
}

#[test]
fn named_gate_rerun_executes_only_that_gate_and_replays_failure_tail() {
    let repo = fixture();
    std::fs::write(
        repo.path().join(".aethyme/gates.toml"),
        r#"
[[gate]]
name = "unrelated"
command = "printf unrelated >> gate-runs.txt"

[[gate]]
name = "spelling"
command = "printf 'diagnostic-one\ndiagnostic-two\n' >&2; exit 7"
"#,
    )
    .unwrap();

    let failed = run(
        repo.path(),
        &[
            "advanced",
            "gates",
            "run",
            "--all",
            "--only",
            "spelling",
            "--no-cache",
        ],
    );
    assert!(!failed.status.success());
    let stdout = String::from_utf8(failed.stdout).unwrap();
    let stderr = String::from_utf8(failed.stderr).unwrap();
    assert!(stdout.contains("spelling"));
    assert!(!stdout.contains("unrelated"));
    assert!(stderr.contains("gate spelling output (last 2 line(s))"));
    assert!(stderr.contains("diagnostic-one"));
    assert!(stderr.contains("diagnostic-two"));
    assert!(!repo.path().join("gate-runs.txt").exists());

    let unknown = run(
        repo.path(),
        &["advanced", "gates", "run", "--all", "--only", "missing"],
    );
    assert!(!unknown.status.success());
    assert!(
        String::from_utf8(unknown.stderr)
            .unwrap()
            .contains("no configured gate named")
    );
}

#[test]
fn submit_replays_a_bounded_gate_failure_tail() {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
    std::fs::write(tmp.path().join("tracked.txt"), "base\n").unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname = 'failure'\ncommand = \"printf 'submit-diagnostic\\n' >&2; exit 1\"\n",
    )
    .unwrap();
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "fixture"]);

    let worktree_owner = tempfile::tempdir().unwrap();
    let root = bind_fixture_worktree_root(tmp.path(), worktree_owner.path());
    let worktree = root.join("submit-failure");
    git(
        tmp.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/submit-failure",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let adopted: serde_json::Value = serde_json::from_str(&stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["start", "--adopt", "--task", "failure output", "--json"],
    )))
    .unwrap();
    let session = adopted["id"].as_i64().unwrap().to_string();
    std::fs::write(worktree.join("tracked.txt"), "changed\n").unwrap();
    git(&worktree, &["add", "tracked.txt"]);
    git(&worktree, &["commit", "-qm", "change"]);

    let failed =
        run_with_managed_worktree_root(&worktree, &root, &["submit", "--session", &session]);
    assert!(!failed.status.success());
    let stderr = String::from_utf8(failed.stderr).unwrap();
    assert!(stderr.contains("gate failure output (last 1 line(s))"));
    assert!(stderr.contains("submit-diagnostic"));
}

#[test]
fn syntactically_valid_gates_can_hide_quality_defects() {
    let repo = fixture();
    std::fs::create_dir_all(repo.path().join("src/api")).unwrap();
    std::fs::write(repo.path().join("src/api/server.rs"), "fn serve() {}\n").unwrap();
    std::fs::create_dir_all(repo.path().join("web")).unwrap();
    std::fs::write(repo.path().join("web/app.ts"), "export const app = 1;\n").unwrap();
    std::fs::write(
        repo.path().join(".aethyme/gates.toml"),
        r#"
[[gate]]
name = "docker-tests"
command = "POSTGRES_PORT=5432 COMPOSE_PROJECT_NAME=app docker compose up --abort-on-container-exit"
cost = 3
triggers = ["src/**", "missing/**"]

[[gate]]
name = "docker-tests-copy"
command = "POSTGRES_PORT=5432   COMPOSE_PROJECT_NAME=app docker compose up --abort-on-container-exit"
cost = 3
triggers = ["src/**", "missing/**"]
"#,
    )
    .unwrap();
    git(repo.path(), &["add", "-A"]);
    git(
        repo.path(),
        &[
            "commit",
            "-qm",
            "quality defects remain syntactically valid",
        ],
    );

    let validated = run(repo.path(), &["advanced", "gates", "validate", "--json"]);
    assert!(
        validated.status.success(),
        "{}",
        String::from_utf8_lossy(&validated.stderr)
    );
    let gates: serde_json::Value = serde_json::from_slice(&validated.stdout).unwrap();
    assert_eq!(gates.as_array().unwrap().len(), 2);
    assert!(gates.as_array().unwrap().iter().all(|gate| {
        gate["cost"] == 3
            && gate["resources"].as_array().unwrap().is_empty()
            && gate["timeout_seconds"].is_null()
    }));

    // This tracked source area is intentionally uncovered by both gates.
    assert_eq!(
        git_output(repo.path(), &["ls-files", "web/app.ts"]),
        "web/app.ts"
    );
}

#[test]
fn gate_doctor_is_exact_head_read_only_and_advisory() {
    let repo = fixture();
    std::fs::write(
        repo.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname='static'\ncommand='touch doctor-must-not-run'\ncost=2\ntriggers=['missing/**']\n",
    )
    .unwrap();
    git(repo.path(), &["add", ".aethyme/gates.toml"]);
    git(repo.path(), &["commit", "-qm", "add static doctor fixture"]);
    let head = git_output(repo.path(), &["rev-parse", "HEAD"]);
    std::fs::write(
        repo.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname='dirty'\ncommand='touch dirty-must-not-run'\ntimeout_seconds=60\n",
    )
    .unwrap();

    let report = stdout(run(repo.path(), &["advanced", "gates", "doctor", "--json"]));
    let report: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["source_head"], head);
    assert_eq!(report["advisory_only"], true);
    assert!(report["probe"].is_null());
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| { finding["id"] == "missing_timeout" && finding["gate"] == "static" })
    );
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| {
                !finding["evidence"].as_array().unwrap().is_empty()
                    && finding["confidence"].is_string()
            })
    );
    assert!(!repo.path().join("doctor-must-not-run").exists());
    assert!(!repo.path().join("dirty-must-not-run").exists());
    assert!(!repo.path().join(".aethyme/broker.db").exists());
}

#[test]
fn gate_doctor_reports_invalid_retention_configuration() {
    let repo = fixture();
    std::fs::write(
        repo.path().join(".aethyme/broker.toml"),
        "[retention]\nstartup_budget_ms = 0\n",
    )
    .unwrap();

    let report: serde_json::Value = serde_json::from_str(&stdout(run(
        repo.path(),
        &["advanced", "gates", "doctor", "--json"],
    )))
    .unwrap();
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| {
                finding["id"] == "invalid_retention_config"
                    && finding["evidence"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|item| item.as_str().unwrap().contains("startup_budget_ms"))
                    && finding["remediation"]
                        .as_str()
                        .unwrap()
                        .contains("broker gc plan")
            })
    );
}

#[test]
fn gate_doctor_probe_is_disposable_resource_aware_and_cache_isolated() {
    let repo = fixture();
    let host_state = tempfile::tempdir().unwrap();
    std::fs::write(
        repo.path().join(".gitignore"),
        "probe-ignored.txt\n.aethyme/broker.db*\n.aethyme/logs/\n.aethyme/run/\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join(".aethyme/gates.toml"),
        r#"
[[gate]]
name = "mutator"
command = "printf changed > tracked.txt; touch probe-untracked.txt probe-ignored.txt"
cost = 1
timeout_seconds = 30
resource_ttl_seconds = 30

[[gate.resources]]
key = "probe_slot"
kind = "exclusive_key"
name = "gate-doctor-cli-probe"
"#,
    )
    .unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "add probe fixture"]);
    let original = std::fs::read_to_string(repo.path().join("tracked.txt")).unwrap();

    let output = common::broker_cli_for_fixture(
        CLI,
        &[
            "advanced", "gates", "doctor", "--probe", "--only", "mutator", "--json",
        ],
        repo.path(),
    )
    .current_dir(repo.path())
    .env("AETHYME_HOST_STATE_DIR", host_state.path())
    .env("AETHYME_HOST_CACHE_DIR", host_state.path().join("cache"))
    .output()
    .unwrap();
    let report: serde_json::Value = serde_json::from_str(&stdout(output)).unwrap();
    assert_eq!(report["probe"]["passed"], true);
    assert_eq!(
        report["probe"]["selected_gates"],
        serde_json::json!(["mutator"])
    );
    assert_eq!(
        report["probe"]["worktree"]["result_cache"],
        "ephemeral_probe_only"
    );
    assert_eq!(
        report["probe"]["outcomes"][0]["acquired_declared_resources"],
        true
    );
    assert_eq!(
        report["probe"]["mutations"]["tracked"],
        serde_json::json!(["tracked.txt"])
    );
    assert_eq!(
        report["probe"]["mutations"]["untracked"],
        serde_json::json!(["probe-untracked.txt"])
    );
    assert_eq!(
        report["probe"]["mutations"]["ignored"],
        serde_json::json!(["probe-ignored.txt"])
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("tracked.txt")).unwrap(),
        original
    );
    assert!(!repo.path().join("probe-untracked.txt").exists());
    assert!(!repo.path().join("probe-ignored.txt").exists());
    let tree = GitRepo::discover(repo.path())
        .unwrap()
        .working_tree_hash()
        .unwrap();
    let store = aethyme_broker::BrokerStore::open_in_repo(repo.path()).unwrap();
    assert!(
        store
            .cached_gate_result("mutator", &tree)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        git_output(repo.path(), &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        1
    );
}

// P0.6: agents read the exit code. A rejected submit used to exit 0 under
// `--json`, and every typed refusal was the same unclassified 1.
#[test]
fn exit_codes_name_the_outcome_an_agent_acts_on() {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
    std::fs::write(tmp.path().join("tracked.txt"), "base\n").unwrap();
    std::fs::write(
        tmp.path().join(".gitignore"),
        ".aethyme/broker.db*\n.aethyme/logs/\n.aethyme/run/\n.aethyme/worktrees/\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname = \"always-fails\"\ncommand = \"exit 7\"\n",
    )
    .unwrap();
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "fixture"]);
    let worktree_owner = tempfile::tempdir().unwrap();
    let root = bind_fixture_worktree_root(tmp.path(), worktree_owner.path());
    let worktree = root.join("codes");
    git(
        tmp.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/codes",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let adopted = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["start", "--adopt", "--task", "exit codes", "--json"],
    ));
    let adopted: serde_json::Value = serde_json::from_str(&adopted).unwrap();
    let session = adopted["id"].as_i64().unwrap().to_string();
    std::fs::write(worktree.join("tracked.txt"), "changed\n").unwrap();
    git(&worktree, &["commit", "-qam", "change"]);

    let rejected = run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session, "--json"],
    );
    assert_eq!(
        rejected.status.code(),
        Some(i32::from(aethyme_broker::exit_status::VERIFICATION_FAILED)),
        "{}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    let outcome: serde_json::Value = serde_json::from_slice(&rejected.stdout).unwrap();
    assert_eq!(outcome["entry"]["status"], "rejected");

    let rejected_text =
        run_with_managed_worktree_root(&worktree, &root, &["submit", "--session", &session]);
    assert_eq!(
        rejected_text.status.code(),
        Some(i32::from(aethyme_broker::exit_status::VERIFICATION_FAILED)),
        "{}",
        String::from_utf8_lossy(&rejected_text.stderr)
    );

    let refused = run_with_managed_worktree_root(
        &worktree,
        &root,
        &[
            "advanced",
            "git",
            "--session",
            &session,
            "--effect",
            "read",
            "--scope",
            "test:codes",
            "--",
            "push",
            "origin",
            "main",
        ],
    );
    assert_eq!(
        refused.status.code(),
        Some(i32::from(aethyme_broker::exit_status::REFUSED)),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
}

// v0.8.1: a gate that could not run on the host (here a missing tool, exit
// 127, classed `environment`; low disk is classed `resource_contention`)
// exits 6, not 4. The inferred classification must direct the agent to inspect
// the log rather than assert whether the code was judged. A repeated `git`
// after `--` is refused plainly instead of steering the caller toward a
// stronger --effect.
#[test]
fn host_failures_exit_environment_and_a_repeated_git_is_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
    std::fs::write(tmp.path().join("tracked.txt"), "base\n").unwrap();
    std::fs::write(
        tmp.path().join(".gitignore"),
        ".aethyme/broker.db*\n.aethyme/logs/\n.aethyme/run/\n.aethyme/worktrees/\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname = \"missing-tool\"\ncommand = \"exit 127\"\n",
    )
    .unwrap();
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "fixture"]);
    let worktree_owner = tempfile::tempdir().unwrap();
    let root = bind_fixture_worktree_root(tmp.path(), worktree_owner.path());
    let worktree = root.join("host");
    git(
        tmp.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/host",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let adopted = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["start", "--adopt", "--task", "host failure", "--json"],
    ));
    let adopted: serde_json::Value = serde_json::from_str(&adopted).unwrap();
    let session = adopted["id"].as_i64().unwrap().to_string();
    std::fs::write(worktree.join("tracked.txt"), "changed\n").unwrap();
    git(&worktree, &["commit", "-qam", "change"]);

    let submitted = run_with_managed_worktree_root(
        &worktree,
        &root,
        &["submit", "--session", &session, "--json"],
    );
    assert_eq!(
        submitted.status.code(),
        Some(i32::from(aethyme_broker::exit_status::ENVIRONMENT)),
        "{}",
        String::from_utf8_lossy(&submitted.stderr)
    );
    let status = stdout(run_with_managed_worktree_root(
        &worktree,
        &root,
        &["status", "--full", "--json"],
    ));
    assert!(status.contains("inspect the gate log"), "{status}");
    assert!(!status.contains("the code was not judged"), "{status}");
    assert!(!status.contains("could not run on this host"), "{status}");
    assert!(
        !status.contains("resubmit without changing code"),
        "{status}"
    );

    let repeated = run_with_managed_worktree_root(
        &worktree,
        &root,
        &[
            "advanced",
            "git",
            "--session",
            &session,
            "--",
            "git",
            "status",
        ],
    );
    assert!(
        repeated.status.success(),
        "{}",
        String::from_utf8_lossy(&repeated.stderr)
    );
}

#[path = "common/json_error.rs"]
mod json_error;
