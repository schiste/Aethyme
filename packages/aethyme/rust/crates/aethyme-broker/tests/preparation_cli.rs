use std::path::Path;
use std::process::{Command, Output};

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

fn run(repo: &Path, state: &Path, args: &[&str]) -> Output {
    common::broker_cli(CLI, args)
        .current_dir(repo)
        .env("AETHYME_HOST_STATE_DIR", state)
        .output()
        .unwrap()
}

fn success_json(output: Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    git(temp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(temp.path().join(".aethyme")).unwrap();
    std::fs::write(
        temp.path().join(".gitignore"),
        "/.aethyme/broker.db*\n/.aethyme/run/\n/node_modules/\n/target/\n/.venv/\n",
    )
    .unwrap();
    for lockfile in [
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "Cargo.lock",
        "uv.lock",
    ] {
        std::fs::write(temp.path().join(lockfile), format!("{lockfile}\n")).unwrap();
    }
    std::fs::write(temp.path().join("work.txt"), "initial\n").unwrap();
    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        r#"schema_version = 1

[[runtimes]]
name = "shell"
command = ["sh", "-c", "mkdir -p .aethyme/run && touch .aethyme/run/runtime-probe-ran && echo shell"]

[[steps]]
name = "npm-pnpm-yarn"
command = ["sh", "-c", "test -n \"$AETHYME_PREPARE_CACHE_DIR\" && mkdir -p node_modules"]
offline_command = ["sh", "-c", "mkdir -p node_modules"]
inputs = ["package-lock.json", "pnpm-lock.yaml", "yarn.lock"]
outputs = ["node_modules/"]
cache = "repository_shared"
required_for_hooks = true

[[steps]]
name = "cargo"
command = ["sh", "-c", "mkdir -p target"]
offline_command = ["sh", "-c", "mkdir -p target"]
inputs = ["Cargo.lock"]
outputs = ["target/"]

[[steps]]
name = "python"
command = ["sh", "-c", "mkdir -p .venv"]
offline_command = ["sh", "-c", "mkdir -p .venv"]
inputs = ["uv.lock"]
outputs = [".venv/"]
"#,
    )
    .unwrap();
    git(temp.path(), &["add", "."]);
    git(temp.path(), &["commit", "-qm", "fixture"]);
    temp
}

#[test]
fn low_space_preparation_preserves_state_and_does_not_run_install() {
    let temp = fixture();
    let state = temp.path().join("host-state");
    let adopted = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "prepare", "--json"],
    ));
    let session = adopted["id"].as_i64().unwrap().to_string();
    let output = common::broker_cli(CLI, &["submit", "prepare", "--session", &session, "--json"])
        .current_dir(temp.path())
        .env("AETHYME_HOST_STATE_DIR", &state)
        .env("AETHYME_TEST_AVAILABLE_BYTES", "0")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        json_error::message(&output).contains("dependency preparation storage"),
        "{}",
        json_error::message(&output)
    );
    for path in [
        "node_modules",
        "target",
        ".venv",
        ".aethyme/run/runtime-probe-ran",
    ] {
        assert!(
            !temp.path().join(path).exists(),
            "preparation created {path} under pressure"
        );
    }
    let status = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(status["state"], "required");
}

#[test]
fn preparation_rechecks_headroom_before_the_next_step() {
    let temp = fixture();
    let config_path = temp.path().join(".aethyme/prepare.toml");
    let mut config: toml::Value =
        toml::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    config["steps"][0]["command"] = toml::Value::Array(
        [
            "sh",
            "-c",
            "mkdir -p node_modules && printf 0 > \"${AETHYME_TEST_AVAILABLE_BYTES#@}\"",
        ]
        .into_iter()
        .map(|value| toml::Value::String(value.into()))
        .collect(),
    );
    std::fs::write(&config_path, toml::to_string(&config).unwrap()).unwrap();
    git(temp.path(), &["add", ".aethyme/prepare.toml"]);
    git(temp.path(), &["commit", "-qm", "fixture storage pressure"]);
    let state = temp.path().join("host-state");
    let adopted = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "prepare", "--json"],
    ));
    let session = adopted["id"].as_i64().unwrap().to_string();
    let reading = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(reading.path(), u64::MAX.to_string()).unwrap();
    let output = common::broker_cli(CLI, &["submit", "prepare", "--session", &session, "--json"])
        .current_dir(temp.path())
        .env("AETHYME_HOST_STATE_DIR", &state)
        .env(
            "AETHYME_TEST_AVAILABLE_BYTES",
            format!("@{}", reading.path().display()),
        )
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        json_error::message(&output).contains("dependency preparation storage"),
        "{}",
        json_error::message(&output)
    );
    assert!(temp.path().join("node_modules").is_dir());
    assert!(
        !temp.path().join("target").exists(),
        "second install ran after reserve was exhausted"
    );
    let status = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(status["state"], "failed");
}

#[test]
fn current_preparation_can_be_read_when_disk_is_full() {
    let temp = fixture();
    let state = temp.path().join("host-state");
    let adopted = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "prepare", "--json"],
    ));
    let session = adopted["id"].as_i64().unwrap().to_string();
    success_json(run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    ));
    let output = common::broker_cli(CLI, &["submit", "prepare", "--session", &session, "--json"])
        .current_dir(temp.path())
        .env("AETHYME_HOST_STATE_DIR", &state)
        .env("AETHYME_TEST_AVAILABLE_BYTES", "0")
        .output()
        .unwrap();
    let report = success_json(output);
    assert_eq!(report["state"], "current");
    assert_eq!(report["steps"], serde_json::json!([]));
}

#[test]
fn preparation_is_explicit_language_neutral_and_invalidates_on_input_change() {
    let temp = fixture();
    let state = temp.path().join("host-state");
    let adopted = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "prepare", "--json"],
    ));
    let session = adopted["id"].as_i64().unwrap().to_string();
    assert_eq!(adopted["preparation"]["state"], "required");
    // Status reads never run a runtime probe.
    assert!(!temp.path().join(".aethyme/run/runtime-probe-ran").exists());

    for output in ["node_modules", "target", ".venv"] {
        assert!(!temp.path().join(output).exists(), "adopt ran preparation");
    }
    let required = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(required["state"], "required");
    assert_eq!(
        required["next_action"],
        format!("aethyme broker submit prepare --session {session}")
    );

    std::fs::write(temp.path().join("work.txt"), "staged work\n").unwrap();
    git(temp.path(), &["add", "work.txt"]);
    let blocked = run(temp.path(), &state, &["hooks", "pre-commit"]);
    assert!(!blocked.status.success());
    let error = String::from_utf8_lossy(&blocked.stderr);
    assert!(
        error.contains("Your staged changes remain unchanged"),
        "{error}"
    );
    assert!(
        error.contains(&format!(
            "aethyme broker submit prepare --session {session}"
        )),
        "{error}"
    );

    let prepared = success_json(run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    ));
    assert_eq!(prepared["state"], "current");
    assert_eq!(prepared["shared_cache_coordinated"], true);
    assert!(prepared["shared_cache_wait_ms"].as_u64().is_some());
    let metrics =
        std::fs::read_to_string(temp.path().join(".aethyme/logs/command-metrics.jsonl")).unwrap();
    let metric = metrics
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|value| value["command"] == "prepare")
        .unwrap();
    assert_eq!(metric["preparation"]["steps"], prepared["steps"]);
    assert_eq!(
        metric["preparation"]["shared_cache_wait_ms"],
        prepared["shared_cache_wait_ms"]
    );
    assert_eq!(prepared["steps"].as_array().map(Vec::len), Some(3));
    for step in prepared["steps"].as_array().unwrap() {
        assert!(step["duration_ms"].as_u64().is_some());
    }
    // A preparation runs the declared probe and keys on its output.
    assert!(temp.path().join(".aethyme/run/runtime-probe-ran").exists());
    assert_eq!(
        prepared["package_store"]["runtimes"][0]["probe_summary"],
        "shell"
    );
    for output in ["node_modules", "target", ".venv"] {
        assert!(temp.path().join(output).is_dir());
    }
    let accepted = run(temp.path(), &state, &["hooks", "pre-commit"]);
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );

    let current = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(current["state"], "current");
    assert_eq!(prepared["digest"], current["expected_digest"]);
    let repeated = success_json(run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    ));
    assert_eq!(repeated["digest"], current["expected_digest"]);
    assert_eq!(repeated["steps"].as_array().map(Vec::len), Some(0));
    std::fs::write(temp.path().join("Cargo.lock"), "changed bytes\n").unwrap();
    let stale = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(stale["state"], "stale");
    assert_ne!(stale["expected_digest"], stale["recorded_digest"]);
}

#[test]
fn offline_preparation_uses_only_explicit_offline_commands() {
    let temp = fixture();
    let state = temp.path().join("host-state");
    let adopted = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "offline", "--json"],
    ));
    let session = adopted["id"].as_i64().unwrap().to_string();
    let prepared = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "--session",
            &session,
            "--offline",
            "--json",
        ],
    ));
    assert_eq!(prepared["offline"], true);
    assert_eq!(prepared["state"], "current");
}

#[test]
fn failed_and_in_progress_preparation_states_are_explicit() {
    let temp = fixture();
    let state = temp.path().join("host-state");
    let adopted = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "failure", "--json"],
    ));
    let session_id = adopted["id"].as_i64().unwrap();
    let session = session_id.to_string();

    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        r#"schema_version = 1

[[steps]]
name = "fails"
command = ["sh", "-c", "exit 7"]
inputs = ["Cargo.lock"]
outputs = ["target/"]
required_for_hooks = true
"#,
    )
    .unwrap();
    let failed = run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    );
    assert!(!failed.status.success());
    let status = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(status["state"], "failed");
    assert!(status["reason"].as_str().unwrap().contains("fails"));

    let state_path = temp.path().join(format!(
        ".aethyme/run/preparation/session-{session_id}.json"
    ));
    std::fs::write(
        &state_path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1,
            "session_id": session_id,
            "state": "in_progress",
            "digest": status["expected_digest"],
            "source_digest": status["source_digest"],
            "started_at": 1,
            "completed_at": null,
            "failed_step": null,
            "exit_code": null,
            "host_lease_id": "lease-evidence",
            "host_lease_generation": 3
        }))
        .unwrap(),
    )
    .unwrap();
    let pending = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(pending["state"], "in_progress");
    let reason = pending["reason"].as_str().unwrap();
    assert!(reason.contains("lease-evidence"), "{reason}");
    assert!(reason.contains("generation 3"), "{reason}");
    assert!(!reason.contains("interrupted"), "{reason}");
    assert_eq!(
        pending["next_action"],
        format!("aethyme broker submit prepare status --session {session} --json")
    );
}

/// A session's agent keeps editing its checkout while a preparation step
/// runs. The guarded exec's ownership audit charges those edits to the step;
/// a step whose command exited 0 must still succeed, not be recorded as
/// "failed with exit Some(0)" and installed again.
#[test]
fn edits_made_while_a_step_runs_do_not_fail_a_succeeding_step() {
    let temp = fixture();
    let state = temp.path().join("host-state");
    let adopted = success_json(run(
        temp.path(),
        &state,
        &[
            "start",
            "--adopt",
            ".",
            "--task",
            "concurrent edit",
            "--json",
        ],
    ));
    let session = adopted["id"].as_i64().unwrap().to_string();
    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        r#"schema_version = 1

[[steps]]
name = "install-while-agent-edits"
command = ["sh", "-c", "echo agent-edit >> work.txt && mkdir -p target"]
inputs = ["Cargo.lock"]
outputs = ["target/"]
"#,
    )
    .unwrap();
    let prepared = run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    );
    let stderr = String::from_utf8_lossy(&prepared.stderr).to_string();
    assert!(
        prepared.status.success(),
        "stdout={}\nstderr={stderr}",
        String::from_utf8_lossy(&prepared.stdout)
    );
    assert!(stderr.contains("work.txt"), "{stderr}");
    let status = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(status["state"], "current", "{status}");
    assert_eq!(
        std::fs::read_to_string(temp.path().join("work.txt")).unwrap(),
        "initial\nagent-edit\n",
        "the edit is kept as it is"
    );
    let metric = last_prepare_metric(temp.path());
    assert_eq!(
        metric["phase_counts"]["prepare_step_ownership_audit_ignored"], 1,
        "{metric}"
    );
}

#[test]
fn prepare_metric_and_record_time_each_configured_step() {
    let temp = fixture();
    let state = temp.path().join("host-state");
    let adopted = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "step timings", "--json"],
    ));
    let session_id = adopted["id"].as_i64().unwrap();
    let session = session_id.to_string();

    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        r#"schema_version = 1

[[steps]]
name = "installs"
command = ["sh", "-c", "mkdir -p node_modules"]
inputs = ["package-lock.json"]
outputs = ["node_modules/"]
cache = "repository_shared"

[[steps]]
name = "fails"
command = ["sh", "-c", "exit 3"]
inputs = ["Cargo.lock"]
outputs = ["target/"]
"#,
    )
    .unwrap();
    let failed = run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    );
    assert!(!failed.status.success());

    let metric = last_prepare_metric(temp.path());
    assert_eq!(
        step_summary(&metric),
        [
            (0, "installs", "repository_shared", "online", "ok"),
            (1, "fails", "worktree_local", "online", "failed"),
        ],
        "{metric}"
    );

    // The record keeps the same per-step timings next to the failed step.
    let record_path = temp.path().join(format!(
        ".aethyme/run/preparation/session-{session_id}.json"
    ));
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    assert_eq!(record["state"], "failed");
    assert_eq!(record["failed_step"], "fails");
    assert_eq!(&record["steps"], &metric["preparation_steps"], "{record}");

    // Fixed, the second step runs for at least its sleep.
    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        r#"schema_version = 1

[[steps]]
name = "installs"
command = ["sh", "-c", "mkdir -p node_modules"]
inputs = ["package-lock.json"]
outputs = ["node_modules/"]
cache = "repository_shared"

[[steps]]
name = "sleeps"
command = ["sh", "-c", "sleep 0.05 && mkdir -p target"]
inputs = ["Cargo.lock"]
outputs = ["target/"]
"#,
    )
    .unwrap();
    let prepared = success_json(run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    ));
    assert_eq!(prepared["state"], "current", "{prepared}");
    let metric = last_prepare_metric(temp.path());
    assert_eq!(
        step_summary(&metric),
        [
            (0, "installs", "repository_shared", "online", "ok"),
            (1, "sleeps", "worktree_local", "online", "ok"),
        ],
        "{metric}"
    );
    assert!(
        metric["preparation_steps"][1]["duration_ms"]
            .as_u64()
            .is_some_and(|millis| millis >= 50),
        "{metric}"
    );
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    assert_eq!(record["state"], "current");
    assert_eq!(&record["steps"], &metric["preparation_steps"], "{record}");

    // A cache hit runs nothing: every step is skipped, in zero time.
    let hit = success_json(run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    ));
    assert_eq!(hit["cache_outcome"]["hit"], true, "{hit}");
    let metric = last_prepare_metric(temp.path());
    assert_eq!(
        step_summary(&metric),
        [
            (0, "installs", "repository_shared", "skipped", "skipped"),
            (1, "sleeps", "worktree_local", "skipped", "skipped"),
        ],
        "{metric}"
    );
    for step in metric["preparation_steps"].as_array().unwrap() {
        assert_eq!(step["duration_ms"], 0, "{step}");
    }
}

/// The command metric line of the most recent `prepare`.
fn last_prepare_metric(repo: &Path) -> serde_json::Value {
    std::fs::read_to_string(repo.join(".aethyme/logs/command-metrics.jsonl"))
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .rfind(|value| value["command"] == "prepare")
        .unwrap()
}

/// `(index, name, cache, mode, outcome)` of each `preparation_steps` entry;
/// every entry must also carry `duration_ms`.
fn step_summary(metric: &serde_json::Value) -> Vec<(u64, &str, &str, &str, &str)> {
    let steps = metric["preparation_steps"]
        .as_array()
        .unwrap_or_else(|| panic!("no preparation_steps attachment: {metric}"));
    steps
        .iter()
        .map(|step| {
            assert!(step["duration_ms"].as_u64().is_some(), "{step}");
            (
                step["index"].as_u64().unwrap(),
                step["name"].as_str().unwrap(),
                step["cache"].as_str().unwrap(),
                step["mode"].as_str().unwrap(),
                step["outcome"].as_str().unwrap(),
            )
        })
        .collect()
}

/// A repository that declares gates but no preparation config (#131 finding 2).
fn gates_without_preparation_fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    git(temp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(temp.path().join(".aethyme")).unwrap();
    std::fs::write(
        temp.path().join(".gitignore"),
        "/.aethyme/broker.db*\n/.aethyme/run/\n/node_modules/\n",
    )
    .unwrap();
    std::fs::write(
        temp.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname = \"quality\"\ncommand = \"true\"\ncost = 1\n",
    )
    .unwrap();
    std::fs::write(temp.path().join("work.txt"), "initial\n").unwrap();
    git(temp.path(), &["add", "-A"]);
    git(
        temp.path(),
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-qm",
            "init",
        ],
    );
    // A dependency directory the primary checkout has and a fresh worktree will not.
    std::fs::create_dir_all(temp.path().join("node_modules/pkg")).unwrap();
    temp
}

/// `not_configured` must not read as "nothing to do" when the repository
/// declares gate commands a fresh worktree cannot satisfy.
#[test]
fn unconfigured_preparation_names_the_consequence_when_gates_exist() {
    let repo = gates_without_preparation_fixture();
    let state = tempfile::tempdir().unwrap();
    let started = success_json(run(
        repo.path(),
        state.path(),
        &["start", "--task", "gates without preparation", "--json"],
    ));
    let session = started["id"].as_i64().unwrap().to_string();

    let status = success_json(run(
        repo.path(),
        state.path(),
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(status["state"], "not_configured");
    let reason = status["reason"].as_str().unwrap();
    assert!(
        reason.contains("gate command"),
        "the reason must state that gates exist: {reason}"
    );
    assert!(
        reason.contains("node_modules"),
        "the reason must name the ignored path the worktree lacks: {reason}"
    );
    assert!(
        status["next_action"].is_string(),
        "a null next_action reads as 'nothing to do here'"
    );
    assert_eq!(
        status["missing_outputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["node_modules"]
    );
}

/// With no gates declared there is nothing to warn about, so the report stays
/// quiet rather than inventing an obligation.
#[test]
fn unconfigured_preparation_stays_quiet_without_gates() {
    let repo = gates_without_preparation_fixture();
    std::fs::remove_file(repo.path().join(".aethyme/gates.toml")).unwrap();
    let state = tempfile::tempdir().unwrap();
    let started = success_json(run(
        repo.path(),
        state.path(),
        &["start", "--task", "no gates", "--json"],
    ));
    let session = started["id"].as_i64().unwrap().to_string();

    let status = success_json(run(
        repo.path(),
        state.path(),
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &session,
            "--json",
        ],
    ));
    assert_eq!(status["state"], "not_configured");
    assert_eq!(
        status["reason"],
        "repository declares no dependency preparation"
    );
    assert!(status["next_action"].is_null());
}

/// A rotation clears the whole repository store, and the step that triggered it
/// still has to run against an existing cache directory: the budget is enforced
/// before this run's directory is created, never after, so the install command
/// never sees `AETHYME_PREPARE_CACHE_DIR` pointing at a directory that the
/// rotation just moved away.
#[test]
fn a_cache_rotation_leaves_this_runs_cache_directory_in_place() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    git(temp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(temp.path().join(".aethyme")).unwrap();
    std::fs::write(
        temp.path().join(".gitignore"),
        "/.aethyme/broker.db*\n/.aethyme/run/\n/node_modules/\n/host-state/\n",
    )
    .unwrap();
    std::fs::write(temp.path().join("pnpm-lock.yaml"), "v1\n").unwrap();
    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        r#"schema_version = 1

[shared_cache]
max_bytes = 1

[[steps]]
name = "deps"
command = ["sh", "-c", "test -d \"$AETHYME_PREPARE_CACHE_DIR\" && mkdir -p node_modules"]
inputs = ["pnpm-lock.yaml"]
outputs = ["node_modules/"]
cache = "repository_shared"
"#,
    )
    .unwrap();
    git(temp.path(), &["add", "."]);
    git(temp.path(), &["commit", "-qm", "fixture"]);
    let state = temp.path().join("host-state");
    let adopted = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "prepare", "--json"],
    ));
    let session = adopted["id"].as_i64().unwrap().to_string();
    success_json(run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    ));

    // Push the repository store over its one-byte budget, then change the
    // lockfile so the next run is a fresh digest that must rotate.
    let store = std::fs::read_dir(state.join("preparation-cache"))
        .unwrap()
        .flatten()
        .next()
        .expect("the first run created the repository store")
        .path();
    std::fs::write(store.join("old-artifact"), "bytes over budget").unwrap();
    std::fs::write(temp.path().join("pnpm-lock.yaml"), "v2\n").unwrap();
    std::fs::remove_dir_all(temp.path().join("node_modules")).unwrap();
    // A background measurement of this store waits after a deadline, and so
    // does one under another cache root.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let deadline_waits = seed_deadline_waits(temp.path(), &store);
    // The first run measured the store, so a repository that never shares
    // the cache would not measure again within the hour: forget that check.
    forget_shared_cache_budget_checks(temp.path());

    let rotated = run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    );
    // The drain runs under the cache lease before any step: it must say so
    // as soon as it starts instead of holding the lease in silence.
    let stderr = String::from_utf8_lossy(&rotated.stderr).into_owned();
    assert!(
        stderr.contains("preparation cache: removing the rotated shared cache")
            && stderr.contains("lease held"),
        "stderr={stderr}"
    );
    let rotated = success_json(rotated);
    assert_eq!(rotated["state"], "current", "{rotated}");
    let operations: Vec<_> = rotated["shared_cache_operations"]
        .as_array()
        .unwrap_or_else(|| panic!("the held operations are reported: {rotated}"))
        .iter()
        .map(|operation| operation["operation"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        operations,
        [
            "waiting_for_cache",
            "rotation_recovery",
            "budget_inventory",
            "rotation_drain",
            "preparation_step"
        ],
        "{rotated}"
    );
    assert_eq!(rotated["schema_version"], 2, "{rotated}");
    assert!(
        rotated["shared_cache_rotation"].is_object(),
        "the over-budget store must be reported as rotated: {rotated}"
    );
    // The inventory stops as soon as it passes the one-byte budget.
    assert_eq!(
        rotated["shared_cache_rotation"]["inventory_complete"],
        false
    );
    assert_eq!(
        rotated["shared_cache_rotation"]["rotation_reason"],
        "budget_exceeded"
    );
    assert!(rotated["shared_cache_rotation"]["bytes_before"].is_null());
    assert!(
        rotated["shared_cache_rotation"]["observed_bytes_lower_bound"]
            .as_u64()
            .unwrap()
            > 1,
        "{rotated}"
    );
    let inventory = rotated["shared_cache_operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|operation| operation["operation"] == "budget_inventory")
        .unwrap();
    assert_eq!(inventory["outcome"], "over_budget", "{rotated}");
    assert!(!store.join("old-artifact").exists());
    assert!(temp.path().join("node_modules").is_dir());
    // The rotated store's wait is over; the other root's is not.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let [(ended, _), (kept, record)] = &deadline_waits;
        assert_eq!(read_meta(temp.path(), ended), "null");
        assert_eq!(&read_meta(temp.path(), kept), record);
    }

    // Within the hour after a check, the next preparation skips the
    // inventory even though the store is over budget again.
    std::fs::write(store.join("old-artifact"), "bytes over budget").unwrap();
    std::fs::write(temp.path().join("pnpm-lock.yaml"), "v3\n").unwrap();
    std::fs::remove_dir_all(temp.path().join("node_modules")).unwrap();
    let skipped = success_json(run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &session, "--json"],
    ));
    assert!(skipped.get("shared_cache_rotation").is_none(), "{skipped}");
    assert!(
        !skipped["shared_cache_operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|operation| operation["operation"] == "budget_inventory"),
        "{skipped}"
    );
    assert!(store.join("old-artifact").exists());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn read_meta(repo: &Path, key: &str) -> String {
    rusqlite::Connection::open(repo.join(".aethyme/broker.db"))
        .unwrap()
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .unwrap()
}

/// Record a measurement wait of `store` under its own cache root and under
/// another one; returns each metadata key with the record written there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn seed_deadline_waits(repo: &Path, store: &Path) -> [(String, String); 2] {
    let db = rusqlite::Connection::open(repo.join(".aethyme/broker.db")).unwrap();
    let stamp: String = db
        .query_row(
            "SELECT key FROM meta WHERE key LIKE 'preparation.shared_cache_budget_checked_at_ms.%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let root_key = stamp.rsplit('.').next().unwrap();
    [root_key, "000000000000"].map(|root_key| {
        let key = format!("preparation.shared_cache_measurement.deadline_wait.{root_key}");
        let record = serde_json::json!({
            "repository": store.file_name().unwrap().to_str().unwrap(),
            "cache_root_key": root_key,
            "store_identity": store_identity_digest(store),
            "consecutive": 1,
            "until_ms": 1,
        })
        .to_string();
        db.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)",
            [&key, &record],
        )
        .unwrap();
        (key, record)
    })
}

/// The digest the broker names a store directory with: of its device, inode
/// and filesystem identifier.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn store_identity_digest(store: &Path) -> String {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::metadata(store).unwrap();
    let path = std::ffi::CString::new(store.as_os_str().as_bytes()).unwrap();
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: the path is NUL-terminated and stat is writable storage.
    assert_eq!(unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) }, 0);
    // SAFETY: the successful call initialized the structure.
    let stat = unsafe { stat.assume_init() };
    let fsid = std::ptr::addr_of!(stat.f_fsid).cast::<u8>();
    // SAFETY: fsid points to the live f_fsid field, read for its exact size.
    let bytes = unsafe { std::slice::from_raw_parts(fsid, std::mem::size_of_val(&stat.f_fsid)) };
    let filesystem_id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let identity = format!(
        r#"{{"device":{},"inode":{},"filesystem_id":"{filesystem_id}"}}"#,
        metadata.dev(),
        metadata.ino()
    );
    format!("{:x}", Sha256::digest(identity.as_bytes()))[..32].to_string()
}

/// Remove the record of when each shared-cache budget check last ran.
fn forget_shared_cache_budget_checks(repo: &Path) {
    let db = rusqlite::Connection::open(repo.join(".aethyme/broker.db")).unwrap();
    let removed = db
        .execute(
            "DELETE FROM meta WHERE key LIKE 'preparation.shared_cache_budget_checked_at_ms.%'",
            [],
        )
        .unwrap();
    assert_eq!(
        removed, 1,
        "the first preparation recorded its budget check"
    );
}

#[path = "common/json_error.rs"]
mod json_error;

/// Two sessions preparing at once is ordinary contention on the host-wide
/// shared cache. The second one waits by default; `--wait 0s` still refuses.
#[test]
fn a_contended_shared_cache_is_waited_for_by_default() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    git(temp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(temp.path().join(".aethyme")).unwrap();
    std::fs::write(
        temp.path().join(".gitignore"),
        "/.aethyme/broker.db*\n/.aethyme/run/\n/node_modules/\n/host-state/\n/step-started\n",
    )
    .unwrap();
    std::fs::write(temp.path().join("pnpm-lock.yaml"), "v1\n").unwrap();
    // The first session holds the shared cache for as long as `release`
    // is absent, so the test controls the contention window exactly.
    let release = temp.path().join("host-state").join("release");
    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        format!(
            r#"schema_version = 1

[[steps]]
name = "deps"
command = ["sh", "-c", "touch step-started; while [ ! -e '{}' ] && [ -e hold ]; do sleep 0.05; done; mkdir -p node_modules"]
inputs = ["pnpm-lock.yaml"]
outputs = ["node_modules/"]
cache = "repository_shared"
"#,
            release.display()
        ),
    )
    .unwrap();
    git(temp.path(), &["add", "."]);
    git(temp.path(), &["commit", "-qm", "fixture"]);
    let state = temp.path().join("host-state");
    let holder = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "holder", "--json"],
    ));
    let holder_id = holder["id"].as_i64().unwrap().to_string();
    let waiter = success_json(run(
        temp.path(),
        &state,
        &[
            "start",
            "--task",
            "waiter",
            "--short-name",
            "waiter",
            "--json",
        ],
    ));
    let waiter_id = waiter["id"].as_i64().unwrap().to_string();
    // Only the holder's checkout blocks in its step.
    std::fs::write(temp.path().join("hold"), "").unwrap();

    let holding = {
        let (repo, state, holder_id) =
            (temp.path().to_path_buf(), state.clone(), holder_id.clone());
        std::thread::spawn(move || {
            run(
                &repo,
                &state,
                &["submit", "prepare", "--session", &holder_id, "--json"],
            )
        })
    };
    let started = std::time::Instant::now();
    while !temp.path().join("step-started").exists() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the holder never started its shared step"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // Another session can read what the holder is doing.
    let holder_status = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &holder_id,
            "--json",
        ],
    ));
    assert_eq!(
        holder_status["current_operation"]["operation"], "preparation_step",
        "{holder_status}"
    );
    assert_eq!(
        holder_status["current_operation"]["detail"], "deps",
        "{holder_status}"
    );
    let waiter_status = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &waiter_id,
            "--json",
        ],
    ));
    assert!(
        waiter_status.get("current_operation").is_none(),
        "{waiter_status}"
    );

    let refused = run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "--session",
            &waiter_id,
            "--wait",
            "0s",
            "--json",
        ],
    );
    assert!(!refused.status.success(), "--wait 0s must still fail fast");
    // Contention is a host condition to wait out, not an unclassified failure.
    assert_eq!(refused.status.code(), Some(6), "{refused:?}");
    // `--json` reports the refusal on stdout; the human form uses stderr.
    let refusal = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(refusal.contains("preparation_cache"), "{refusal}");

    let waiting = {
        let (repo, state, waiter_id) =
            (temp.path().to_path_buf(), state.clone(), waiter_id.clone());
        std::thread::spawn(move || {
            run(
                &repo,
                &state,
                &["submit", "prepare", "--session", &waiter_id, "--json"],
            )
        })
    };
    // Long enough for the waiter to reach the held cache, and for an
    // immediate refusal to have returned.
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(
        !waiting.is_finished(),
        "prepare without --wait must wait for the shared cache, not refuse"
    );
    // The waiting session says what it waits on.
    let waiting_status = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "status",
            "--session",
            &waiter_id,
            "--json",
        ],
    ));
    assert_eq!(
        waiting_status["current_operation"]["operation"], "waiting_for_cache",
        "{waiting_status}"
    );
    assert_eq!(
        waiting_status["waiting_on"]["session_id"].to_string(),
        holder_id,
        "{waiting_status}"
    );
    assert_eq!(
        waiting_status["waiting_on"]["current_operation"]["detail"], "deps",
        "{waiting_status}"
    );
    std::fs::write(&release, "").unwrap();

    success_json(holding.join().unwrap());
    let waited = waiting.join().unwrap();
    let waited_stderr = String::from_utf8_lossy(&waited.stderr).into_owned();
    assert!(
        waited_stderr.contains("waiting up to 600s"),
        "stderr={waited_stderr}"
    );
    // The waiter names what the holder is doing, not only that it waits.
    assert!(
        waited_stderr.contains(&format!("the holder, session {holder_id}"))
            && waited_stderr.contains("running preparation step \"deps\""),
        "stderr={waited_stderr}"
    );
    let waited = success_json(waited);
    assert_eq!(waited["state"], "current", "{waited}");
    assert!(
        waited["shared_cache_wait_ms"].as_u64().unwrap() >= 500,
        "{waited}"
    );
}

/// With `max_concurrent`, a second session prepares while the first is still
/// inside its shared step, instead of waiting for it.
#[test]
fn a_shared_cache_admits_concurrent_preparations_when_the_repository_opts_in() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    git(temp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(temp.path().join(".aethyme")).unwrap();
    std::fs::write(
        temp.path().join(".gitignore"),
        "/.aethyme/broker.db*\n/.aethyme/run/\n/node_modules/\n/host-state/\n/step-started\n/hold\n",
    )
    .unwrap();
    std::fs::write(temp.path().join("pnpm-lock.yaml"), "v1\n").unwrap();
    let release = temp.path().join("host-state").join("release");
    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        format!(
            r#"schema_version = 1

[[steps]]
name = "deps"
command = ["sh", "-c", "touch step-started; while [ ! -e '{}' ] && [ -e hold ]; do sleep 0.05; done; mkdir -p node_modules"]
inputs = ["pnpm-lock.yaml"]
outputs = ["node_modules/"]
cache = "repository_shared"

[shared_cache]
max_concurrent = 2
"#,
            release.display()
        ),
    )
    .unwrap();
    git(temp.path(), &["add", "."]);
    git(temp.path(), &["commit", "-qm", "fixture"]);
    let state = temp.path().join("host-state");
    // This test exercises shared-cache concurrency, so the independent host
    // install pool needs two slots even when warning pressure halves its limit.
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("preparation.toml"),
        "[installs]\nmax_concurrent = 4\n",
    )
    .unwrap();
    let start = |task: &str| {
        let started = success_json(run(
            temp.path(),
            &state,
            &["start", "--task", task, "--short-name", task, "--json"],
        ));
        started["id"].as_i64().unwrap().to_string()
    };
    let holder = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "holder", "--json"],
    ));
    let holder_id = holder["id"].as_i64().unwrap().to_string();
    let (first_id, second_id) = (start("first"), start("second"));

    // The first preparation finds a free cache whose budget was never
    // checked, so it holds the cache alone and checks it.
    let first = success_json(run(
        temp.path(),
        &state,
        &["submit", "prepare", "--session", &first_id, "--json"],
    ));
    assert_eq!(first["shared_cache_mode"], "exclusive", "{first}");

    std::fs::write(temp.path().join("hold"), "").unwrap();
    let holding = {
        let (repo, state, holder_id) = (temp.path().to_path_buf(), state.clone(), holder_id);
        std::thread::spawn(move || {
            run(
                &repo,
                &state,
                &["submit", "prepare", "--session", &holder_id, "--json"],
            )
        })
    };
    let started = std::time::Instant::now();
    while !temp.path().join("step-started").exists() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the holder never started its shared step"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // The holder is still in its step: `--wait 0s` proves nothing waited.
    let alongside = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "--session",
            &second_id,
            "--wait",
            "0s",
            "--json",
        ],
    ));
    assert_eq!(alongside["state"], "current", "{alongside}");
    assert_eq!(alongside["shared_cache_mode"], "shared", "{alongside}");
    assert!(!holding.is_finished(), "the holder must still be preparing");

    std::fs::write(&release, "").unwrap();
    let held = success_json(holding.join().unwrap());
    assert_eq!(held["shared_cache_mode"], "shared", "{held}");
}

/// A sharing preparation that takes the cache alone for its budget check
/// trades it for a share before its steps: a second session prepares while
/// the first is still inside its step, instead of waiting for its install.
#[test]
fn a_budget_check_holds_the_cache_alone_only_until_its_steps_start() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    git(temp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(temp.path().join(".aethyme")).unwrap();
    std::fs::write(
        temp.path().join(".gitignore"),
        "/.aethyme/broker.db*\n/.aethyme/run/\n/.aethyme/logs/\n/node_modules/\n/host-state/\n/step-started\n/hold\n",
    )
    .unwrap();
    std::fs::write(temp.path().join("pnpm-lock.yaml"), "v1\n").unwrap();
    let release = temp.path().join("host-state").join("release");
    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        format!(
            r#"schema_version = 1

[[steps]]
name = "deps"
command = ["sh", "-c", "touch step-started; while [ ! -e '{}' ] && [ -e hold ]; do sleep 0.05; done; mkdir -p node_modules"]
inputs = ["pnpm-lock.yaml"]
outputs = ["node_modules/"]
cache = "repository_shared"

[shared_cache]
max_concurrent = 2
"#,
            release.display()
        ),
    )
    .unwrap();
    git(temp.path(), &["add", "."]);
    git(temp.path(), &["commit", "-qm", "fixture"]);
    let state = temp.path().join("host-state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("preparation.toml"),
        "[installs]\nmax_concurrent = 4\n",
    )
    .unwrap();
    let holder = success_json(run(
        temp.path(),
        &state,
        &["start", "--adopt", ".", "--task", "holder", "--json"],
    ));
    let holder_id = holder["id"].as_i64().unwrap().to_string();
    let second = success_json(run(
        temp.path(),
        &state,
        &[
            "start",
            "--task",
            "second",
            "--short-name",
            "second",
            "--json",
        ],
    ));
    let second_id = second["id"].as_i64().unwrap().to_string();

    // The cache's budget was never checked, so the holder takes it alone to
    // check it, then holds its step open. `--wait 0s`: trading the cache
    // for a share must not spend a wait budget the holder does not have.
    std::fs::write(temp.path().join("hold"), "").unwrap();
    let holding = {
        let (repo, state, holder_id) = (temp.path().to_path_buf(), state.clone(), holder_id);
        std::thread::spawn(move || {
            run(
                &repo,
                &state,
                &[
                    "submit",
                    "prepare",
                    "--session",
                    &holder_id,
                    "--wait",
                    "0s",
                    "--json",
                ],
            )
        })
    };
    let started = std::time::Instant::now();
    while !temp.path().join("step-started").exists() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the holder never started its step"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // `--wait 0s` proves the second preparation did not wait for the step.
    let alongside = success_json(run(
        temp.path(),
        &state,
        &[
            "submit",
            "prepare",
            "--session",
            &second_id,
            "--wait",
            "0s",
            "--json",
        ],
    ));
    assert_eq!(alongside["state"], "current", "{alongside}");
    assert_eq!(alongside["shared_cache_mode"], "shared", "{alongside}");
    assert!(!holding.is_finished(), "the holder must still be preparing");

    std::fs::write(&release, "").unwrap();
    let held = success_json(holding.join().unwrap());
    assert_eq!(held["state"], "current", "{held}");
    assert_eq!(held["shared_cache_mode"], "exclusive", "{held}");
    let metrics =
        std::fs::read_to_string(temp.path().join(".aethyme/logs/command-metrics.jsonl")).unwrap();
    let downgraded = metrics
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|value| value["command"] == "prepare")
        .any(|value| {
            // One occurrence beside a timing is left implicit in a row.
            let count = |name: &str| {
                value["phase_counts"][name]
                    .as_u64()
                    .unwrap_or_else(|| u64::from(value["phase_timings_ms"][name].is_u64()))
            };
            count("shared_cache_downgraded_to_shared") == 1
                && count("shared_cache_downgrade_wait_floor") == 1
        });
    assert!(downgraded, "{metrics}");
}

/// A preparation that waited for the shared cache longer than its `--wait`
/// still waits for a busy install slot, instead of failing at once with the
/// cache it queued for.
#[test]
fn a_long_cache_wait_leaves_a_full_wait_for_an_install_slot() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let state = temp.path().join("host-state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("preparation.toml"),
        "[installs]\nmax_concurrent = 1\n",
    )
    .unwrap();
    // Each repository's step runs until the test releases that repository.
    let repository = |name: &str| {
        let repo = temp.path().join(name);
        std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(
            repo.join(".gitignore"),
            "/.aethyme/broker.db*\n/.aethyme/run/\n/.aethyme/logs/\n/node_modules/\n",
        )
        .unwrap();
        std::fs::write(repo.join("pnpm-lock.yaml"), "v1\n").unwrap();
        let mark = temp.path().join(name).with_extension("started");
        let release = temp.path().join(name).with_extension("release");
        std::fs::write(
            repo.join(".aethyme/prepare.toml"),
            format!(
                r#"schema_version = 1

[[steps]]
name = "deps"
command = ["sh", "-c", "touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done; mkdir -p node_modules"]
inputs = ["pnpm-lock.yaml"]
outputs = ["node_modules/"]
cache = "repository_shared"
"#,
                mark.display(),
                release.display()
            ),
        )
        .unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "fixture"]);
        repo
    };
    let start = |repo: &Path, task: &str| {
        let args = ["start", "--task", task, "--short-name", task, "--json"];
        let started = success_json(run(repo, &state, &args));
        started["id"].as_i64().unwrap().to_string()
    };
    let prepare = |repo: &Path, session: &str, wait: &str, log: &str| {
        common::broker_cli(
            CLI,
            &[
                "submit",
                "prepare",
                "--session",
                session,
                "--wait",
                wait,
                "--json",
            ],
        )
        .current_dir(repo)
        .env("AETHYME_HOST_STATE_DIR", &state)
        .stdout(std::process::Stdio::piped())
        .stderr(std::fs::File::create(temp.path().join(log)).unwrap())
        .spawn()
        .unwrap()
    };
    let until = |what: &str, ready: &mut dyn FnMut() -> bool| {
        let started = std::time::Instant::now();
        while !ready() {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(90),
                "{what}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let says = |log: &str, text: &str| {
        std::fs::read_to_string(temp.path().join(log)).is_ok_and(|said| said.contains(text))
    };
    let slot_wait = "waiting for one of 1 host install slot(s)";

    let (one, two) = (repository("one"), repository("two"));
    let (holder, late, other) = (
        start(&one, "holder"),
        start(&one, "late"),
        start(&two, "other"),
    );
    let holding = prepare(&one, &holder, "60s", "holder.log");
    until("the holder never started its step", &mut || {
        temp.path().join("one.started").exists()
    });
    // Another repository is next in line for the only slot.
    let queued = prepare(&two, &other, "120s", "other.log");
    until("the other repository never queued", &mut || {
        says("other.log", slot_wait)
    });
    // Following the holder starts only once the whole `--wait` is spent.
    let mut waiting = prepare(&one, &late, "6s", "late.log");
    until(
        "the late preparation never followed the holder",
        &mut || says("late.log", "waiting for session"),
    );
    std::fs::write(temp.path().join("one.release"), "").unwrap();
    success_json(holding.wait_with_output().unwrap());
    until("the late preparation never reached the slot", &mut || {
        says("late.log", slot_wait) || waiting.try_wait().unwrap().is_some()
    });
    std::fs::write(temp.path().join("two.release"), "").unwrap();
    success_json(queued.wait_with_output().unwrap());
    let prepared = success_json(waiting.wait_with_output().unwrap());
    assert_eq!(prepared["state"], "current", "{prepared}");
}

/// A repository whose one installing step opts in to `restore`. The step
/// appends a line to `counter` each time its command runs and writes a tree.
fn restore_fixture(mode: &str, counter: &Path) -> tempfile::TempDir {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    git(temp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(temp.path().join(".aethyme")).unwrap();
    std::fs::write(
        temp.path().join(".gitignore"),
        "/.aethyme/broker.db*\n/.aethyme/run/\n/.aethyme/logs/\n/node_modules/\n",
    )
    .unwrap();
    std::fs::write(temp.path().join("package-lock.json"), "lock one\n").unwrap();
    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        format!(
            r#"schema_version = 1

[[steps]]
name = "installs"
command = ["sh", "-c", "echo ran >> '{}' && mkdir -p node_modules/pkg && head -c 300000 /dev/zero > node_modules/pkg/lib.bin && ln -sfn pkg/lib.bin node_modules/link"]
inputs = ["package-lock.json"]
outputs = ["node_modules/"]
cache = "repository_shared"
restore = "{mode}"
"#,
            counter.display()
        ),
    )
    .unwrap();
    git(temp.path(), &["add", "."]);
    git(temp.path(), &["commit", "-qm", "fixture"]);
    temp
}

fn prepare_new_session(
    repo: &Path,
    state: &Path,
    task: &str,
) -> (std::path::PathBuf, serde_json::Value) {
    let started = success_json(run(repo, state, &["start", "--task", task, "--json"]));
    let session = started["id"].as_i64().unwrap().to_string();
    let worktree = std::path::PathBuf::from(started["worktree_path"].as_str().unwrap());
    let prepared = success_json(run(
        repo,
        state,
        &["submit", "prepare", "--session", &session, "--json"],
    ));
    assert_eq!(prepared["state"], "current", "{prepared}");
    (worktree, last_prepare_metric(repo))
}

/// How many times a span ran in a metrics row. A row leaves one occurrence
/// beside a timing implicit, so a counter that was also timed has no entry.
fn phase_count(metric: &serde_json::Value, name: &str) -> u64 {
    metric["phase_counts"][name]
        .as_u64()
        .unwrap_or_else(|| u64::from(metric["phase_timings_ms"][name].is_u64()))
}

fn command_runs(counter: &Path) -> usize {
    std::fs::read_to_string(counter).map_or(0, |text| text.lines().count())
}

#[test]
fn a_second_session_with_the_same_inputs_restores_by_clone_and_a_changed_lock_installs() {
    let scratch = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let counter = scratch.path().join("runs");
    let repo = restore_fixture("clone", &counter);
    let state = tempfile::tempdir().unwrap();

    let (first, metric) = prepare_new_session(repo.path(), state.path(), "first");
    assert_eq!(command_runs(&counter), 1);
    assert_eq!(step_summary(&metric)[0].4, "ok", "{metric}");
    if metric["prepare_dependency_sharing"]["import_method"] != "clone" {
        // No copy-on-write on this volume: snapshots are not taken, which
        // the next assertions would read as a failure.
        assert_eq!(phase_count(&metric, "prepare_step_restore_miss"), 1);
        return;
    }
    assert_eq!(
        phase_count(&metric, "prepare_step_snapshot_written"),
        1,
        "{metric}"
    );
    assert_eq!(metric["prepare_step_restores"][0]["reason"], "absent");

    let (second, metric) = prepare_new_session(repo.path(), state.path(), "second");
    assert_eq!(command_runs(&counter), 1, "the command must not run again");
    assert_eq!(step_summary(&metric)[0].4, "restored", "{metric}");
    assert_eq!(
        phase_count(&metric, "prepare_step_restore_hit"),
        1,
        "{metric}"
    );
    assert_eq!(metric["prepare_step_restores"][0]["outcome"], "hit");
    assert_eq!(
        std::fs::read(second.join("node_modules/pkg/lib.bin"))
            .unwrap()
            .len(),
        300_000
    );
    assert_eq!(
        std::fs::read_link(second.join("node_modules/link")).unwrap(),
        Path::new("pkg/lib.bin")
    );
    // The two checkouts are independent after the clone.
    std::fs::write(second.join("node_modules/pkg/lib.bin"), b"edited").unwrap();
    assert_eq!(
        std::fs::read(first.join("node_modules/pkg/lib.bin"))
            .unwrap()
            .len(),
        300_000
    );

    // Different inputs never see the snapshot: the command runs.
    let started = success_json(run(
        repo.path(),
        state.path(),
        &["start", "--task", "third", "--json"],
    ));
    let third = std::path::PathBuf::from(started["worktree_path"].as_str().unwrap());
    std::fs::write(third.join("package-lock.json"), "lock two\n").unwrap();
    let session = started["id"].as_i64().unwrap().to_string();
    success_json(run(
        repo.path(),
        state.path(),
        &["submit", "prepare", "--session", &session, "--json"],
    ));
    let metric = last_prepare_metric(repo.path());
    assert_eq!(
        command_runs(&counter),
        2,
        "a changed lockfile installs again"
    );
    assert_eq!(step_summary(&metric)[0].4, "ok", "{metric}");
    assert_eq!(metric["prepare_step_restores"][0]["reason"], "absent");
}

#[test]
fn seed_mode_clones_the_snapshot_and_still_runs_the_command() {
    let scratch = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let counter = scratch.path().join("runs");
    let repo = restore_fixture("seed", &counter);
    let state = tempfile::tempdir().unwrap();
    let (_first, metric) = prepare_new_session(repo.path(), state.path(), "first");
    if metric["prepare_dependency_sharing"]["import_method"] != "clone" {
        return;
    }
    let (second, metric) = prepare_new_session(repo.path(), state.path(), "second");
    // The command ran again, over the cloned tree.
    assert_eq!(
        metric["prepare_step_restores"][0]["outcome"], "hit",
        "{metric}"
    );
    assert_eq!(command_runs(&counter), 2, "seed still runs the command");
    assert_eq!(step_summary(&metric)[0].4, "ok", "{metric}");
    assert_eq!(
        std::fs::read(second.join("node_modules/pkg/lib.bin"))
            .unwrap()
            .len(),
        300_000
    );
}

/// A repository with a real pnpm project (about 100,000 files, 1.1 GB, like
/// the busiest repository's `node_modules/`) whose one
/// step is the frozen install Mockup's `prepare.toml` declares.
fn pnpm_fixture(mode: &str) -> tempfile::TempDir {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    git(temp.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(temp.path().join(".aethyme")).unwrap();
    std::fs::write(
        temp.path().join(".gitignore"),
        "/.aethyme/broker.db*\n/.aethyme/run/\n/.aethyme/logs/\n/node_modules/\n",
    )
    .unwrap();
    std::fs::write(
        temp.path().join("package.json"),
        r#"{"name":"bench","private":true,"version":"1.0.0","devDependencies":{"typescript":"5.9.3","eslint":"9.39.1","vite":"7.2.4","vitest":"4.0.14","react":"19.2.0","react-dom":"19.2.0","@types/node":"24.10.1","prettier":"3.6.2","next":"15.5.6","webpack":"5.102.1","@mui/material":"7.3.5","@mui/icons-material":"7.3.5","@emotion/react":"11.14.0","@emotion/styled":"11.14.1","aws-sdk":"2.1692.0","@aws-sdk/client-s3":"3.930.0","@aws-sdk/client-dynamodb":"3.930.0","googleapis":"164.1.0","@babel/core":"7.28.5","storybook":"9.1.15","@storybook/react-vite":"9.1.15","lodash":"4.17.21","rxjs":"7.8.2","date-fns":"4.1.0","@tanstack/react-query":"5.90.9","zod":"4.1.12","tailwindcss":"4.1.17","jest":"30.2.0","@types/react":"19.2.3","@typescript-eslint/eslint-plugin":"8.46.4","sass":"1.94.0","puppeteer-core":"24.29.1"}}"#,
    )
    .unwrap();
    let lock = Command::new("pnpm")
        .args(["install", "--lockfile-only", "--ignore-scripts"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        lock.status.success(),
        "{}",
        String::from_utf8_lossy(&lock.stderr)
    );
    std::fs::write(
        temp.path().join(".aethyme/prepare.toml"),
        format!(
            r#"schema_version = 1

[[steps]]
name = "javascript-dependencies"
command = ["bash", "-c", "export CI=1; exec pnpm install --frozen-lockfile --prod=false --prefer-offline --ignore-scripts --store-dir \"$AETHYME_PREPARE_CACHE_DIR/pnpm-store\" --reporter=append-only >&2"]
inputs = ["package.json", "pnpm-lock.yaml"]
outputs = ["node_modules/"]
cache = "repository_shared"
restore = "{mode}"
"#
        ),
    )
    .unwrap();
    git(temp.path(), &["add", "."]);
    git(temp.path(), &["commit", "-qm", "fixture"]);
    temp
}

/// Named benchmark `shared-prepare-cache-pnpm`: the first session prepares a
/// real pnpm project, the second has the same lockfile. Prints each
/// preparation's wall time and its step outcome. Run with
/// `cargo test -p aethyme-broker --test preparation_cli benchmark_ -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark: needs pnpm and the network"]
fn benchmark_two_sessions_with_the_same_lockfile_on_a_real_pnpm_project() {
    for mode in ["none", "seed"] {
        let repo = pnpm_fixture(mode);
        let state = tempfile::tempdir().unwrap();
        let mut rows = Vec::new();
        for task in ["first", "second", "third"] {
            let started = std::time::Instant::now();
            let (worktree, metric) = prepare_new_session(repo.path(), state.path(), task);
            let wall = started.elapsed();
            let tsc = Command::new(worktree.join("node_modules/.bin/tsc"))
                .arg("--version")
                .output()
                .unwrap();
            assert!(
                tsc.status.success(),
                "{task} under restore={mode}: node_modules unusable"
            );
            rows.push(format!(
                "restore={mode} session={task} prepare_wall_ms={} metric_ms={} step={:?} restore={} steps={}",
                wall.as_millis(),
                metric["duration_ms"],
                step_summary(&metric)[0].4,
                metric["prepare_step_restores"],
                metric["preparation_steps"][0]["duration_ms"],
            ));
        }
        println!("{}", rows.join("\n"));
    }
}

/// Two steps that count how often their commands ran.
struct Counted {
    temp: tempfile::TempDir,
    session: String,
    cache_root: Option<tempfile::TempDir>,
}

impl Counted {
    fn new(first: &str) -> Self {
        let temp = fixture();
        let step = |name: &str, command: &str, output: &str, cache: &str| {
            format!(
                "[[steps]]\nname = \"{name}\"\ncommand = [\"sh\", \"-c\", '{command}']\n\
                 inputs = [\"Cargo.lock\"]\noutputs = [\"{output}\"]\n{cache}\n"
            )
        };
        let config = format!(
            "schema_version = 1\n{}{}",
            step(
                "first",
                &format!("mkdir -p .aethyme/run && echo x >> .aethyme/run/first && {first}"),
                "node_modules/",
                "cache = \"repository_shared\"",
            ),
            step(
                "second",
                "echo x >> .aethyme/run/second && mkdir -p target",
                "target/",
                "",
            ),
        );
        std::fs::write(temp.path().join(".aethyme/prepare.toml"), config).unwrap();
        git(temp.path(), &["add", ".aethyme/prepare.toml"]);
        git(temp.path(), &["commit", "-qm", "counted steps"]);
        let mut counted = Self {
            temp,
            session: String::new(),
            cache_root: None,
        };
        let adopted = success_json(counted.cli(&["start", "--adopt", ".", "--task", "counted"]));
        counted.session = adopted["id"].as_i64().unwrap().to_string();
        counted
    }

    fn cli(&self, args: &[&str]) -> Output {
        let mut args = args.to_vec();
        args.push("--json");
        let mut command = common::broker_cli(CLI, &args);
        command
            .current_dir(self.temp.path())
            .env(
                "AETHYME_HOST_STATE_DIR",
                self.temp.path().join("host-state"),
            )
            .env(
                "AETHYME_HOST_CACHE_DIR",
                self.temp.path().join("host-cache"),
            );
        if let Some(root) = &self.cache_root {
            command.env("AETHYME_PREPARATION_CACHE_ROOT", root.path());
        }
        command.output().unwrap()
    }

    fn prepare(&self) -> Output {
        self.cli(&["submit", "prepare", "--session", &self.session])
    }

    fn state(&self) -> serde_json::Value {
        success_json(self.cli(&["submit", "prepare", "status", "--session", &self.session]))["state"]
            .clone()
    }

    fn runs(&self) -> (usize, usize) {
        let count = |name: &str| {
            std::fs::read_to_string(self.temp.path().join(".aethyme/run").join(name))
                .map_or(0, |text| text.lines().count())
        };
        (count("first"), count("second"))
    }

    fn record_path(&self) -> std::path::PathBuf {
        self.temp.path().join(format!(
            ".aethyme/run/preparation/session-{}.json",
            self.session
        ))
    }

    /// Leave the record as a preparer that stopped after `finished` steps
    /// would: in progress under a lease it no longer holds.
    fn interrupt_after(&self, finished: usize) {
        let (lease, generation): (String, i64) =
            rusqlite::Connection::open(self.temp.path().join("host-state/host-resources.db"))
                .unwrap()
                .query_row(
                    "SELECT lease_id, generation FROM resource_leases
                     WHERE state = 'released' ORDER BY generation DESC LIMIT 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
        let mut record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(self.record_path()).unwrap()).unwrap();
        record["state"] = "in_progress".into();
        record["completed_at"] = serde_json::Value::Null;
        record["host_lease_id"] = lease.into();
        record["host_lease_generation"] = generation.into();
        record["steps"].as_array_mut().unwrap().truncate(finished);
        std::fs::write(self.record_path(), serde_json::to_vec(&record).unwrap()).unwrap();
        assert_eq!(self.state(), "interrupted");
    }
}

#[test]
fn an_interrupted_run_that_had_finished_every_step_is_accepted_without_running_again() {
    let counted = Counted::new("mkdir -p node_modules");
    success_json(counted.prepare());
    counted.interrupt_after(2);
    let report = success_json(counted.prepare());
    assert_eq!(report["state"], "current");
    assert_eq!(report["steps"], serde_json::json!([]));
    assert!(
        report["next_action"]
            .as_str()
            .unwrap()
            .contains("verified after an interrupted preparation"),
        "{report}"
    );
    assert_eq!(counted.runs(), (1, 1));
    assert_eq!(counted.state(), "current");
}

#[test]
fn an_interrupted_run_resumes_after_its_last_finished_step() {
    let counted = Counted::new("mkdir -p node_modules");
    success_json(counted.prepare());
    counted.interrupt_after(1);
    let report = success_json(counted.prepare());
    assert_eq!(report["state"], "current");
    assert_eq!(counted.state(), "current");
    assert_eq!(counted.runs(), (1, 2), "only the unfinished step ran");
}

#[test]
fn an_interrupted_run_with_a_missing_output_installs_everything_again() {
    let counted = Counted::new("mkdir -p node_modules");
    success_json(counted.prepare());
    counted.interrupt_after(2);
    std::fs::remove_dir_all(counted.temp.path().join("target")).unwrap();
    let report = success_json(counted.prepare());
    assert_eq!(report["state"], "current");
    assert_eq!(counted.state(), "current");
    assert_eq!(counted.runs(), (2, 2));
}

#[test]
fn a_step_that_leaves_no_usable_output_is_never_recorded_as_ready() {
    for first in ["true", "ln -s .aethyme node_modules"] {
        let counted = Counted::new(first);
        let output = counted.prepare();
        assert!(!output.status.success(), "{first}");
        let message = json_error::message(&output);
        assert!(message.contains("node_modules"), "{first}: {message}");
        // Status itself refuses a symlinked output, so read what was recorded.
        let record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(counted.record_path()).unwrap()).unwrap();
        assert_eq!(record["state"], "failed", "{first}");
        assert_eq!(counted.runs(), (1, 0), "{first}: the next step ran");
    }
}

#[test]
fn a_cache_root_replaced_while_a_step_runs_fails_the_preparation() {
    // Only an operator-named root has a captured identity to compare with.
    let mut counted = Counted::new(
        "mkdir -p node_modules \
         && root=\"$(dirname \"$(dirname \"$AETHYME_PREPARE_CACHE_DIR\")\")\" \
         && mv \"$root\" \"$root.moved\" && mkdir \"$root\"",
    );
    counted.cache_root = Some(common::canonical_tempdir());
    let output = counted.prepare();
    assert!(!output.status.success());
    let message = json_error::message(&output);
    assert!(message.contains("preparation-cache root"), "{message}");
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(counted.record_path()).unwrap()).unwrap();
    assert_eq!(record["state"], "failed");
    assert_eq!(counted.runs(), (1, 0));
}

#[test]
fn preparation_refused_before_any_step_runs_nothing() {
    let counted = Counted::new("mkdir -p node_modules");
    let offline = counted.cli(&[
        "submit",
        "prepare",
        "--session",
        &counted.session,
        "--offline",
    ]);
    assert!(!offline.status.success());
    let message = json_error::message(&offline);
    assert!(message.contains("first"), "{message}");

    std::fs::write(
        counted.temp.path().join(".aethyme/gates.toml"),
        "[[gate]]\nname =\n",
    )
    .unwrap();
    let unreadable = counted.prepare();
    assert!(!unreadable.status.success());
    let message = json_error::message(&unreadable);
    assert!(message.contains("gates.toml"), "{message}");

    assert_eq!(counted.runs(), (0, 0));
    assert!(!counted.record_path().exists(), "nothing was recorded");
}

#[test]
fn preparation_refused_an_install_slot_records_nothing_and_runs_no_step() {
    use aethyme_broker::{
        HOST_RESOURCE_REQUEST_SCHEMA_VERSION, HostResourceCoordinator, HostResourceKind,
        HostResourceRequest, HostResourceRequirement,
    };

    let counted = Counted::new("mkdir -p node_modules");
    let state = counted.temp.path().join("host-state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("preparation.toml"),
        "[installs]\nmax_concurrent = 1\n",
    )
    .unwrap();
    // This process holds the only install slot.
    HostResourceCoordinator::open(&state.join("host-resources.db"))
        .unwrap()
        .acquire(&HostResourceRequest {
            schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: "held-install".into(),
            repository: "another-repository".into(),
            worktree_fingerprint: "a".repeat(64),
            run_id: "held-install".into(),
            ttl_seconds: 600,
            holder_pid: Some(std::process::id()),
            resources: vec![HostResourceRequirement {
                key: "preparation_install".into(),
                resource: HostResourceKind::Capacity {
                    pool: "aethyme-prepare-installs".into(),
                    units: 1,
                    limit: 1,
                    pressure: None,
                },
            }],
        })
        .unwrap();

    let refused = counted.cli(&[
        "submit",
        "prepare",
        "--session",
        &counted.session,
        "--wait",
        "0s",
    ]);
    assert_eq!(refused.status.code(), Some(6), "{refused:?}");
    let message = json_error::message(&refused);
    assert!(message.contains("install"), "{message}");
    assert_eq!(counted.runs(), (0, 0));
    assert!(!counted.record_path().exists(), "nothing was recorded");
}

#[test]
fn preparation_under_an_untrusted_policy_is_refused_and_no_step_runs() {
    let counted = Counted::new("mkdir -p node_modules");
    // The workspace exports the test escape to every test process; without it
    // nothing has approved this repository's commands.
    let refused = common::broker_cli(
        CLI,
        &["submit", "prepare", "--session", &counted.session, "--json"],
    )
    .current_dir(counted.temp.path())
    .env(
        "AETHYME_HOST_STATE_DIR",
        counted.temp.path().join("host-state"),
    )
    .env(
        "AETHYME_HOST_CACHE_DIR",
        counted.temp.path().join("host-cache"),
    )
    .env_remove("AETHYME_TRUST_NONINTERACTIVE_FOR_TESTS")
    .output()
    .unwrap();

    assert!(!refused.status.success(), "{refused:?}");
    let message = json_error::message(&refused);
    assert!(
        message.contains("refusing to run repository-defined commands"),
        "{message}"
    );
    assert_eq!(counted.runs(), (0, 0), "a step left its marker");
    assert!(!counted.record_path().exists(), "nothing was recorded");
}

#[test]
fn a_prepare_while_the_recorded_one_is_in_progress_is_refused_and_runs_no_step() {
    let counted = Counted::new("mkdir -p node_modules");
    let status =
        success_json(counted.cli(&["submit", "prepare", "status", "--session", &counted.session]));
    // A record under a lease nothing has released: the run is still in progress.
    let record = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "session_id": counted.session.parse::<i64>().unwrap(),
        "state": "in_progress",
        "digest": status["expected_digest"],
        "source_digest": status["source_digest"],
        "started_at": 1,
        "completed_at": null,
        "failed_step": null,
        "exit_code": null,
        "host_lease_id": "lease-evidence",
        "host_lease_generation": 3
    }))
    .unwrap();
    std::fs::create_dir_all(counted.record_path().parent().unwrap()).unwrap();
    std::fs::write(counted.record_path(), &record).unwrap();
    assert_eq!(counted.state(), "in_progress");

    let refused = counted.prepare();

    assert!(!refused.status.success(), "{refused:?}");
    let message = json_error::message(&refused);
    assert!(
        message.contains("is already in progress or has unresolved cleanup"),
        "{message}"
    );
    assert_eq!(counted.runs(), (0, 0), "a step ran");
    assert_eq!(std::fs::read(counted.record_path()).unwrap(), record);
}

fn failure_message(output: Output) -> String {
    assert!(!output.status.success(), "{output:?}");
    json_error::message(&output)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_repository_without_preparation_steps_is_refused_and_records_nothing() {
    let counted = Counted::new("mkdir -p node_modules");
    std::fs::remove_file(counted.temp.path().join(".aethyme/prepare.toml")).unwrap();

    let message = failure_message(counted.prepare());

    assert!(
        message.contains("repository declares no preparation steps"),
        "{message}"
    );
    assert!(!counted.record_path().exists());
}

#[test]
fn an_input_that_cannot_be_read_is_refused_before_any_step() {
    let counted = Counted::new("mkdir -p node_modules");
    let input = counted.temp.path().join("Cargo.lock");
    std::fs::remove_file(&input).unwrap();
    std::fs::create_dir(&input).unwrap();

    let message = failure_message(counted.prepare());

    assert!(message.contains("Cargo.lock"), "{message}");
    assert_eq!(counted.runs(), (0, 0));
    assert!(!counted.record_path().exists());
}

/// A verdict that cannot be written is not reported as ready, and the next
/// run that can write it accepts the finished install.
#[cfg(unix)]
#[test]
fn an_accepted_interrupted_run_that_cannot_be_recorded_stays_interrupted() {
    let counted = Counted::new("mkdir -p node_modules");
    success_json(counted.prepare());
    counted.interrupt_after(2);
    let records = counted.record_path().parent().unwrap().to_path_buf();
    set_mode(&records, 0o500);

    let refused = counted.prepare();
    set_mode(&records, 0o700);

    let message = failure_message(refused);
    assert!(message.contains("run/preparation"), "{message}");
    assert_eq!(counted.state(), "interrupted");
    assert_eq!(counted.runs(), (1, 1), "nothing ran again");
    success_json(counted.prepare());
    assert_eq!(counted.state(), "current");
    assert_eq!(counted.runs(), (1, 1));
}

#[cfg(unix)]
#[test]
fn a_run_that_cannot_record_its_steps_is_not_ready_and_installs_again() {
    // The first step, once, stops the record directory taking new files.
    let counted = Counted::new(
        "mkdir -p node_modules && { [ -e .aethyme/run/locked ] \
         || { touch .aethyme/run/locked && chmod 500 .aethyme/run/preparation; }; }",
    );
    let records = counted.record_path().parent().unwrap().to_path_buf();

    let refused = counted.prepare();
    set_mode(&records, 0o700);

    let message = failure_message(refused);
    assert!(message.contains("run/preparation"), "{message}");
    assert_eq!(counted.runs(), (1, 1));
    assert_eq!(counted.state(), "interrupted");
    success_json(counted.prepare());
    assert_eq!(counted.state(), "current");
    assert_eq!(counted.runs(), (2, 2), "no step was taken as finished");
}

#[test]
fn a_step_log_that_cannot_be_written_does_not_fail_the_preparation() {
    let counted = Counted::new("mkdir -p node_modules && echo installed >&2");
    success_json(counted.prepare());
    let mut logs = Vec::new();
    find_step_logs(counted.temp.path(), &mut logs);
    assert_eq!(logs.len(), 1, "where the step output is logged: {logs:?}");
    std::fs::remove_file(&logs[0]).unwrap();
    std::fs::create_dir(&logs[0]).unwrap();
    std::fs::write(counted.temp.path().join("Cargo.lock"), "changed\n").unwrap();

    let report = success_json(counted.prepare());

    assert_eq!(report["state"], "current", "{report}");
    assert_eq!(counted.runs(), (2, 2));
    assert!(logs[0].is_dir());
}

fn find_step_logs(directory: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().unwrap().is_dir() {
            find_step_logs(&entry.path(), found);
        } else if name == "preparation-output.log" || name.ends_with(".output.log") {
            found.push(entry.path());
        }
    }
}

/// A runtime reinstalled with the same output keeps the preparation current,
/// and the record takes the new executable so later reads need no probe.
#[cfg(unix)]
#[test]
fn a_runtime_reinstalled_with_the_same_output_is_recorded_without_running_again() {
    let counted = Counted::new("mkdir -p node_modules");
    std::fs::create_dir_all(counted.temp.path().join(".aethyme/run")).unwrap();
    let tool = counted.temp.path().join(".aethyme/run/tool");
    let install = |body: &str| {
        std::fs::write(&tool, format!("#!/bin/sh\necho v1\n{body}")).unwrap();
        set_mode(&tool, 0o755);
        std::fs::metadata(&tool).unwrap().len()
    };
    install("");
    let config_path = counted.temp.path().join(".aethyme/prepare.toml");
    let config = std::fs::read_to_string(&config_path).unwrap();
    std::fs::write(
        &config_path,
        format!(
            "{config}\n[[runtimes]]\nname = \"tool\"\ncommand = [\"{}\"]\n",
            tool.display()
        ),
    )
    .unwrap();
    success_json(counted.prepare());
    let reinstalled = install("# reinstalled\n");

    let report = success_json(counted.prepare());

    assert_eq!(report["state"], "current");
    assert_eq!(report["steps"], serde_json::json!([]));
    assert_eq!(counted.runs(), (1, 1));
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(counted.record_path()).unwrap()).unwrap();
    assert_eq!(record["runtimes"][0]["size"], reinstalled, "{record}");
}

/// The report states where the shared cache went and why.
#[test]
fn the_configured_shared_cache_root_is_reported_and_an_operator_root_wins() {
    for (configured, operator, resolved, reason) in [
        ("host", false, "host", "configured"),
        ("worktree_volume", true, "host", "takes precedence"),
        ("auto", true, "host", "takes precedence"),
    ] {
        let case = format!("{configured} operator={operator}");
        let mut counted = Counted::new("mkdir -p node_modules");
        counted.cache_root = operator.then(common::canonical_tempdir);
        let config_path = counted.temp.path().join(".aethyme/prepare.toml");
        let config = std::fs::read_to_string(&config_path).unwrap();
        std::fs::write(
            &config_path,
            format!("{config}\n[shared_cache]\nroot = \"{configured}\"\nmax_bytes = 0\n"),
        )
        .unwrap();

        let report = success_json(counted.prepare());

        let placement = &report["package_store"]["cache_root_placement"];
        assert_eq!(placement["resolved"], resolved, "{case}: {report}");
        assert!(
            placement["reason"].as_str().unwrap().contains(reason),
            "{case}: {placement}"
        );
        assert_eq!(counted.runs(), (1, 1), "{case}");
    }
}

/// Without its directory in the shared cache, no command runs and the lease is
/// given back.
#[test]
fn a_cache_directory_that_cannot_be_created_runs_no_step() {
    let mut counted = Counted::new(
        "mkdir -p node_modules && echo \"$AETHYME_PREPARE_CACHE_DIR\" > .aethyme/run/cache-dir",
    );
    counted.cache_root = Some(common::canonical_tempdir());
    success_json(counted.prepare());
    let cache_dir =
        std::fs::read_to_string(counted.temp.path().join(".aethyme/run/cache-dir")).unwrap();
    let repository = Path::new(cache_dir.trim()).parent().unwrap().to_path_buf();
    std::fs::write(counted.temp.path().join("Cargo.lock"), "changed\n").unwrap();
    let status =
        success_json(counted.cli(&["submit", "prepare", "status", "--session", &counted.session]));
    let blocked = repository.join(&status["expected_digest"].as_str().unwrap()[..12]);
    std::fs::write(&blocked, "in the way").unwrap();

    let message = failure_message(counted.prepare());

    assert!(
        message.contains(blocked.file_name().unwrap().to_str().unwrap()),
        "{message}"
    );
    assert_eq!(counted.runs(), (1, 1));
    std::fs::remove_file(blocked).unwrap();
    success_json(counted.prepare());
    assert_eq!(counted.runs(), (2, 2));
}

#[test]
fn a_lease_database_that_cannot_be_opened_runs_no_step() {
    let counted = Counted::new("mkdir -p node_modules");
    let database = counted.temp.path().join("host-state/host-resources.db");
    if database.exists() {
        std::fs::remove_file(&database).unwrap();
    }
    std::fs::create_dir_all(&database).unwrap();

    let message = failure_message(counted.prepare());

    assert!(
        message.contains("host resource") || message.contains("host-resources"),
        "{message}"
    );
    assert_eq!(counted.runs(), (0, 0));
    assert!(!counted.record_path().exists());
}

/// With `--json` stdout holds one JSON document, the report or the refusal,
/// and what a step printed stays on stderr and in the step log. Without it a
/// step's stdout is still the command's.
#[test]
fn json_preparation_keeps_step_output_off_stdout() {
    let counted = Counted::new(
        "mkdir -p node_modules && echo step-said-out && echo step-said-err >&2 \
         && [ ! -e .aethyme/run/fail ]",
    );
    let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();

    let prepared = counted.prepare();

    assert!(prepared.status.success(), "{prepared:?}");
    let report: serde_json::Value = serde_json::from_slice(&prepared.stdout)
        .unwrap_or_else(|error| panic!("stdout is not one JSON document: {error}; {prepared:?}"));
    assert_eq!(report["state"], "current", "{report}");
    let stderr = text(&prepared.stderr);
    assert!(
        stderr.contains("step-said-out\n") && stderr.contains("step-said-err\n"),
        "the step's output stays visible: {stderr}"
    );
    let mut logs = Vec::new();
    find_step_logs(counted.temp.path(), &mut logs);
    let log = std::fs::read_to_string(&logs[0]).unwrap();
    assert!(
        log.contains("--- stdout") && log.contains("step-said-out\n"),
        "{log}"
    );

    // A failing step: the refusal is the one document.
    let fail = counted.temp.path().join(".aethyme/run/fail");
    std::fs::write(&fail, "").unwrap();
    std::fs::write(counted.temp.path().join("Cargo.lock"), "changed\n").unwrap();
    let failed = counted.prepare();
    let message = failure_message(failed.clone());
    assert!(message.contains("first"), "{message}");
    assert!(text(&failed.stderr).contains("step-said-out\n"));

    // For people nothing changed.
    std::fs::remove_file(&fail).unwrap();
    let shown = common::broker_cli(CLI, &["submit", "prepare", "--session", &counted.session])
        .current_dir(counted.temp.path())
        .env(
            "AETHYME_HOST_STATE_DIR",
            counted.temp.path().join("host-state"),
        )
        .env(
            "AETHYME_HOST_CACHE_DIR",
            counted.temp.path().join("host-cache"),
        )
        .output()
        .unwrap();
    assert!(shown.status.success(), "{shown:?}");
    let stdout = text(&shown.stdout);
    assert!(
        stdout.contains("step-said-out\n") && stdout.contains("Preparation Current for session"),
        "{shown:?}"
    );
    assert!(!text(&shown.stderr).contains("step-said-out"), "{shown:?}");
}
