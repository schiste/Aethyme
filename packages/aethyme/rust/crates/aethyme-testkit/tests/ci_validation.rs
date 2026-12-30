//! Text contracts for the deliberately explicit CI schedule. YAML syntax is
//! validated separately; these checks guard ownership of expensive coverage.
use std::path::Path;

fn workflow(name: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    std::fs::read_to_string(root.join(".github/workflows").join(name)).unwrap()
}

/// Extract an explicitly indented mapping body, excluding adjacent mappings.
fn block<'a>(text: &'a str, header: &str) -> Vec<&'a str> {
    let indent = header.len() - header.trim_start().len();
    let mut lines = text.lines();
    assert!(lines.any(|line| line == header), "missing {header}");
    lines
        .take_while(|line| {
            line.trim().is_empty()
                || line.trim_start().starts_with('#')
                || line.len() - line.trim_start().len() > indent
        })
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .collect()
}

#[test]
fn ready_pull_requests_run_scoped_read_only_regressions() {
    let ci = workflow("pr-regression.yml");
    assert_eq!(
        block(&ci, "on:"),
        [
            "  pull_request:",
            "    branches: [main, master]",
            "    types: [opened, reopened, ready_for_review, synchronize, edited]",
        ]
    );
    assert_eq!(block(&ci, "permissions:"), ["  contents: read"]);
    assert!(!ci.contains("secrets."));
    assert!(ci.contains("!github.event.pull_request.draft"));
    assert!(ci.contains("github.event.changes.base"));
    assert!(ci.contains("cancel-in-progress: true"));
    for line in ci.lines().filter(|line| line.contains("uses: ")) {
        let action = line.split_once("uses: ").unwrap().1;
        if !action.starts_with("./") {
            let sha = action
                .split_once('@')
                .unwrap()
                .1
                .split_whitespace()
                .next()
                .unwrap();
            assert!(
                sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
                "{action}"
            );
        }
    }
    // The event can describe a base older than the shallow merge checkout.
    let scope = block(&ci, "  scope:").join("\n");
    assert!(scope.contains("fetch-depth: 2"));
    assert!(scope.contains("BASE=$(git rev-parse --verify HEAD^1)"));
    assert!(scope.contains(r#"echo "base=$BASE" >> "$GITHUB_OUTPUT""#));
    assert!(scope.contains("base: ${{ steps.paths.outputs.base }}"));
    assert!(block(&ci, "  rust:").contains(&"          BASE: ${{ needs.scope.outputs.base }}"));
    assert!(!ci.contains("github.event.pull_request.base.sha"));
    assert!(ci.contains(r#"git diff --no-renames --name-only -z "$BASE" HEAD"#));
    assert!(ci.contains("python3 .github/scripts/pr-regression.py"));
    for (job, flag, run) in [
        ("evaluation", "evaluation", "python -m pytest -q tests"),
        ("processes", "macos", "tests/test_runner_*.py"),
        (
            "rust",
            "rust",
            r#"test-like-ci.sh --changed --base "$BASE""#,
        ),
        ("windows", "windows", "scripts/windows-release-smoke.ps1"),
    ] {
        let lines = block(&ci, &format!("  {job}:"));
        let predicate = format!("needs.scope.outputs.{flag} == 'true'");
        assert!(lines.iter().any(|line| line.contains(&predicate)), "{job}");
        assert!(lines.iter().any(|line| line.contains(run)), "{job}");
    }
    let build = block(&ci, "  rust:").join("\n");
    assert!(build.contains("--print-selection"));
    assert_eq!(build.matches("test-like-ci.sh --archive").count(), 1);
    assert!(build.contains("cargo nextest list --locked --workspace"));
    assert!(build.contains("if-no-files-found: error"));
    let tests = block(&ci, "  rust-tests:").join("\n");
    for required in [
        "needs: [scope, rust]",
        "needs.scope.outputs.rust == 'true'",
        "fail-fast: false",
        "shard: [1, 2, 3, 4, 5, 6, 7, 8]",
        "test-like-ci.sh --from-archive",
        r#"--partition "hash:${{ matrix.shard }}/8""#,
        r#"--selection "$selection""#,
    ] {
        assert!(tests.contains(required), "missing {required}");
    }
    assert!(build.contains("name: pr-rust-tests"));
    assert!(tests.contains("name: pr-rust-tests"));
    assert!(!tests.contains("continue-on-error"));
    assert!(ci.contains("--test ci_validation"));
}

#[test]
#[cfg(unix)]
fn pr_regression_selection_covers_mixed_changes_and_preserves_path_boundaries() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let script = root.join(".github/scripts/pr-regression.py");
    for (paths, expected) in [
        ("docs/start.md\0", vec![]),
        (
            "packages/aethyme-eval/tests/test_score.py\0",
            vec!["evaluation"],
        ),
        (
            "packages/aethyme-eval/src/aethyme_eval/runner/backend_headless.py\0",
            vec!["evaluation", "macos"],
        ),
        (
            "packages/aethyme/rust/crates/aethyme-cli/src/main_windows/commands.rs\0",
            vec!["rust", "windows"],
        ),
        (
            "packages/aethyme-eval/tests/x.py\0packages/aethyme/rust/crates/aethyme-broker/src/lib.rs\0",
            vec!["evaluation", "rust"],
        ),
        ("docs/example\npackages/aethyme/rust/example.rs\0", vec![]),
        (
            ".github/workflows/pr-regression.yml\0",
            vec!["contracts", "rust"],
        ),
        ("rust-toolchain.toml\0", vec!["rust"]),
        (
            "packages/aethyme/rust/crates/aethyme-testkit/tests/ci_validation.rs\0",
            vec!["contracts"],
        ),
    ] {
        let mut child = Command::new("python3")
            .arg(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(paths.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let flags = String::from_utf8(out.stdout).unwrap();
        let selected = flags
            .lines()
            .filter_map(|line| line.strip_suffix("=true"))
            .collect::<Vec<_>>();
        assert_eq!(selected, expected, "{paths:?}");
    }
}

/// Keep the full release suites manual. PR jobs validate the contract,
/// scan added lines and test the affected product paths.
#[test]
fn pull_requests_trigger_only_the_expected_checks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let mut triggered = Vec::new();
    for entry in std::fs::read_dir(root.join(".github/workflows")).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let on = block(&text, "on:");
        if on.iter().any(|line| {
            line.trim_start().starts_with("pull_request")
                || line.trim_start().starts_with("merge_group")
        }) {
            triggered.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    triggered.sort();
    assert_eq!(
        triggered,
        [
            "cross-process-contract.yml",
            "pr-regression.yml",
            "secret-check.yml"
        ]
    );

    // Heavy work runs only when a release is cut, never on a merge to main.
    // OSS CI, Aethyme Gates and the release targets run by hand on a branch;
    // release.yml dispatches OSS CI as its suite. The tap's dispatch publishes, so its
    // branch-free rehearsal (one light job, path-filtered) stays on push.
    for name in ["oss-ci.yml", "release-targets.yml", "aethyme-gates.yml"] {
        let text = workflow(name);
        assert_eq!(block(&text, "on:"), ["  workflow_dispatch:"], "{name}");
    }
    // The Windows smoke runs on request; a
    // release tag builds and smokes the Windows zip in release.yml.
    assert_eq!(
        block(&workflow("windows-release.yml"), "on:"),
        ["  workflow_dispatch:"]
    );
    let tap = workflow("homebrew-tap.yml");
    assert!(block(&tap, "on:").contains(&"  push:"));
    // A release calls the tap workflow from a tag push, so the event name cannot
    // tell a rehearsal from a publication; only the absent tag can.
    assert!(tap.contains("if [ -z \"$INPUT_TAG\" ]; then"));
    assert!(tap.contains("            mode=rehearse"));
    assert!(!tap.contains("\"$EVENT_NAME\" = push"));
    assert!(!tap.contains("github.event_name == 'push'"));
    assert!(workflow("release.yml").contains("uses: ./.github/workflows/homebrew-tap.yml"));

    // Main runs what the pull-request lane used to be the only run of.
    let oss = workflow("oss-ci.yml");
    let controls = block(&oss, "  broker-performance-controls:");
    assert!(
        !controls
            .iter()
            .any(|line| line.contains("github.event_name"))
    );
}

#[test]
fn main_guards_the_generated_policy_on_push() {
    let oss = workflow("oss-ci.yml");
    let guard = block(&oss, "  enhance-policy-guard:");
    assert!(guard.contains(&"    if: github.event_name == 'push'"));
    assert!(
        guard
            .iter()
            .any(|line| line.contains("0000000000000000000000000000000000000000"))
    );
    assert!(guard.contains(&"          save-if: false"));
    assert!(guard.contains(&"        run: cargo test --locked -p aethyme-enhance"));
    assert!(
        guard.contains(&"        run: cargo test --locked -p aethyme-cli --test it -- enhance_cli")
    );
    assert!(
        !guard
            .iter()
            .any(|line| line.contains("macos") || line.contains("windows"))
    );
}

#[test]
fn main_has_one_automatic_full_workspace_owner() {
    let oss = workflow("oss-ci.yml");
    assert_eq!(block(&oss, "on:"), ["  workflow_dispatch:"]);
    // `rust-tests` keeps the required check name. The suite itself is built
    // once into a nextest archive and run in ten hash partitions; the verdict
    // job requires the build, every shard and the performance controls.
    let rust = block(&oss, "  rust-tests:");
    assert!(rust.contains(&"    if: ${{ !cancelled() && github.event_name != 'push' }}"));
    assert!(rust.contains(&"    needs: [classify_changes, rust-tests-build, rust-tests-shard, broker-performance-controls]"));
    let build = block(&oss, "  rust-tests-build:");
    // The build starts with the run: it must not wait for the classifier.
    // Everything that consumes it (shards, verdict, telemetry) stays gated.
    assert!(
        !build
            .iter()
            .any(|line| line.trim_start().starts_with("needs:")),
        "the test build must not wait for classify_changes"
    );
    assert!(build.contains(&"    if: ${{ !cancelled() && github.event_name != 'push' }}"));
    // The workspace suite runs under nextest. `cargo test --workspace
    // --examples` once stood in for it, but a target flag narrows cargo's
    // selection to examples only, so it ran three binaries.
    assert!(build.contains(
        &"        run: ../scripts/test-like-ci.sh --archive \"$RUNNER_TEMP/rust-tests.tar.zst\""
    ));
    assert!(
        !build
            .iter()
            .any(|line| line.contains("cargo build --locked --workspace --bins")),
        "the test build already produces the product binaries"
    );
    let shard = block(&oss, "  rust-tests-shard:");
    assert!(shard.contains(&"    needs: [classify_changes, rust-tests-build]"));
    assert!(shard.contains(&"    if: ${{ !cancelled() && needs.rust-tests-build.result == 'success' && (needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true')) }}"));
    assert!(shard.contains(&"      fail-fast: false"));
    assert!(shard.contains(&"        shard: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]"));
    assert!(shard.contains(&"        run: ../scripts/test-like-ci.sh --from-archive \"$RUNNER_TEMP/rust-tests-archive/rust-tests.tar.zst\" --partition \"plan:${{ matrix.shard }}/10\""));
    assert!(shard.contains(&"          path: packages/aethyme/rust/target/nextest/ci/junit.xml"));
    // nextest runs neither example targets nor doctests, and the
    // release-manifest assertions in
    // `crates/aethyme-broker/examples/release_manifest.rs` live in an example.
    // They run in a job of their own, beside the workspace suite, whenever the
    // suite is dispatched.
    let examples = block(&oss, "  rust-examples-doctests:");
    assert!(examples.contains(&"    needs: classify_changes"));
    assert!(examples.contains(&"    if: ${{ !cancelled() && github.event_name != 'push' && (needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true')) }}"));
    assert!(examples.contains(&"        run: cargo test --locked --workspace --examples"));
    assert!(examples.contains(&"        run: cargo test --locked --workspace --doc"));
    // The job-level event guard and the full-suite/parity step guards are
    // explicit. Unknown classifier results must select the full suite.
    let rust_conditions = rust
        .iter()
        .filter(|line| line.trim_start().starts_with("if:"))
        .map(|line| line.trim())
        .collect::<Vec<_>>();
    assert_eq!(
        rust_conditions,
        [
            "if: ${{ !cancelled() && github.event_name != 'push' }}",
            "if: ${{ needs.classify_changes.result == 'success' && (needs.classify_changes.outputs.docs_fast == 'true' || needs.classify_changes.outputs.performance_fast == 'true') }}",
            "if: ${{ needs.classify_changes.result == 'success' && (needs.classify_changes.outputs.docs_fast == 'true' || needs.classify_changes.outputs.performance_fast == 'true') }}",
            "if: ${{ needs.classify_changes.result == 'success' && needs.classify_changes.outputs.performance_fast == 'true' }}",
            "if: ${{ needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true') }}",
            "if: ${{ always() && needs.rust-tests-build.result == 'success' && (needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true')) }}",
            "if: ${{ always() && needs.rust-tests-build.result == 'success' && (needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true')) }}",
            "if: ${{ always() && needs.rust-tests-build.result == 'success' && (needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true')) }}",
            "if: ${{ always() && needs.rust-tests-build.result == 'success' && (needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true')) }}",
        ],
        "Not on push; parity toolchain and parity on either fast path; performance validation; the full-suite verdict; four telemetry steps"
    );
    assert!(rust.contains(&"        run: bash .github/scripts/validate-performance-fast-lane.sh"));
    // A skipped or failed build, shard or control job fails the verdict.
    assert!(rust.contains(&"          [[ \"$BUILD\" == success && \"$SHARDS\" == success && \"$CONTROLS\" == success ]]"));
    assert!(rust.contains(&"          BUILD: ${{ needs.rust-tests-build.result }}"));
    assert!(rust.contains(&"          SHARDS: ${{ needs.rust-tests-shard.result }}"));
    assert!(rust.contains(&"          CONTROLS: ${{ needs.broker-performance-controls.result }}"));

    // The lightweight Python coverage belongs to the full lane too, in a job
    // of its own beside the build. Pin its condition and exact suites.
    let controls = block(&oss, "  broker-performance-controls:");
    assert!(controls.contains(&"    needs: classify_changes"));
    assert!(controls.contains(&"    if: ${{ !cancelled() && (needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true')) }}"));
    assert_eq!(
        controls
            .iter()
            .filter(|line| line.trim() == "-s packages/aethyme-eval/benchmarks/performance \\")
            .count(),
        4
    );
    assert_eq!(
        controls
            .iter()
            .filter(|line| line.trim().starts_with("python3 -m unittest discover"))
            .count(),
        4
    );
    assert_eq!(
        controls
            .iter()
            .filter_map(|line| line.trim().strip_prefix("-p "))
            .collect::<Vec<_>>(),
        [
            "'test_broker_latency.py' -v",
            "'test_broker_concurrent_submit.py' -v",
            "'test_git_worktree_config.py' -v",
            "'test_git_worktree_options.py' -v",
        ]
    );
    assert!(
        !controls
            .iter()
            .any(|line| line.contains("cargo") || line.contains("go run"))
    );

    let gates = workflow("aethyme-gates.yml");
    assert_eq!(block(&gates, "on:"), ["  workflow_dispatch:"]);
    // Nothing picks a narrower scope: no event or ref decides it.
    assert!(gates.contains("echo \"scope=full\" >> \"$GITHUB_OUTPUT\""));
    assert!(!gates.contains("scope=changed"));
    let job = block(&gates, "  gates:");
    // Unless a pull-request run already tested this exact tree, every gate
    // runs (`main_skips_only_the_gates_a_pr_run_tested_on_the_same_tree`), and
    // cargo-test runs in shards
    // (`the_cargo_test_jobs_run_the_pull_request_suite`). The job always runs;
    // only the tree lookup is limited to pushes.
    assert!(!job.iter().any(|line| line.starts_with("    if:")));
    assert!(block(&gates, "  tested-tree:").contains(&"        if: github.event_name == 'push'"));
    assert_eq!(
        job.iter()
            .filter(|line| line.trim_start().starts_with("if:"))
            .copied()
            .collect::<Vec<_>>(),
        [
            "        if: failure()",
            "        if: ${{ !cancelled() }}",
            "        if: ${{ !cancelled() }}"
        ]
    );
}

/// The cargo-test gate timed out on main with the runner almost idle, and a gate
/// refused to start on a runner short of disk. The workflow owns both answers.
#[test]
fn main_gates_use_the_whole_runner_and_keep_their_storage_reserve() {
    let gates = workflow("aethyme-gates.yml");
    let run = block(&gates, "      - name: Run all gates");
    assert!(run.contains(&"          AETHYME_GATE_BUILD_JOBS: \"4\""));
    assert!(run.contains(&"          AETHYME_GATE_TEST_THREADS: \"4\""));

    // Passing gates print no detail, so the workflow records it. A summary
    // problem must not change the verdict the gates reached.
    let summary = block(&gates, "      - name: Summarize the gates");
    assert!(summary.contains(&"          set -uo pipefail"));
    assert!(
        summary.contains(
            &"            echo \"::warning::The gate telemetry could not be summarized.\""
        )
    );
    assert!(gates.contains("      - name: Upload the gate telemetry"));

    let job = &gates[gates.find("\n  gates:\n").unwrap()..];
    let free = job
        .find("      - name: Free runner disk when it is low")
        .unwrap();
    assert!(free < job.find("      - name: Checkout").unwrap());
    let step = block(&gates, "      - name: Free runner disk when it is low");
    assert!(step.contains(&"          if [ \"$free\" -lt 30 ]; then"));
}

#[test]
fn main_gate_router_prebuild_reuses_the_managed_debug_target() {
    let gates = workflow("aethyme-gates.yml");
    let locate_cache = gates.find("      - name: Locate the gates").unwrap();
    let cache = gates
        .find("      - name: Cache the gates' managed build")
        .unwrap();
    let build = gates
        .find("      - name: Build aethyme in the gates' managed cache")
        .unwrap();
    let run = gates.find("      - name: Run all gates").unwrap();
    assert!(locate_cache < cache && cache < build && build < run);
    assert!(
        !gates.contains("Cache the aethyme release build"),
        "the gate router must not be built twice in separate targets"
    );

    let build_step = block(
        &gates,
        "      - name: Build aethyme in the gates' managed cache",
    )
    .join("\n");
    for setting in [
        "CHAU7_CTO_OPTIM_ACTIVE: \"1\"",
        "CARGO_INCREMENTAL: \"0\"",
        "CARGO_BUILD_JOBS: \"4\"",
        "CARGO_PROFILE_DEV_DEBUG: \"1\"",
        "CARGO_TARGET_DIR: ${{ env.GATE_CACHE_DIR }}",
        "run: cargo build --locked --manifest-path packages/aethyme/rust/Cargo.toml --bin aethyme",
    ] {
        assert!(
            build_step.contains(setting),
            "gate-router prebuild must match the cross-process gate profile: missing {setting}"
        );
    }
    assert!(gates[run..].contains("aethyme=\"$GATE_CACHE_DIR/debug/aethyme\""));
}

/// The prebuild only helps if it fills the cache the contract gate builds in.
/// After 8c5509b95 gave that gate its own `managed_cache.key`, this job kept
/// warming another one and the gate compiled from nothing (170 s on main).
#[test]
fn main_gate_cache_is_the_contract_gates_managed_cache() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let policy = std::fs::read_to_string(root.join(".aethyme/gates.toml")).unwrap();
    let gate = policy
        .split("[[gate]]")
        .find(|gate| gate.contains("name = \"cross-process-contract\""))
        .unwrap();
    let cache = gate
        .split("[gate.managed_cache]")
        .nth(1)
        .expect("cross-process-contract declares a managed cache");
    let key = cache
        .lines()
        .find_map(|line| line.trim().strip_prefix("key = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .expect("managed cache key");
    let gates = workflow("aethyme-gates.yml");
    let expected = format!("/{key}\" >> \"$GITHUB_ENV\"");
    assert!(
        gates.contains(&expected),
        "the main gates job must warm the contract gate's managed cache `{key}`"
    );
}

/// The broker refreshes source mtimes before a gate with a managed cache, so
/// cargo rebuilds the workspace however warm the cache is. The contract gate
/// must run the router Aethyme Gates built when one is offered, and the main
/// job must offer it.
#[test]
fn contract_gate_runs_the_prebuilt_router_on_main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let policy = std::fs::read_to_string(root.join(".aethyme/gates.toml")).unwrap();
    let gate = policy
        .split("[[gate]]")
        .find(|gate| gate.contains("name = \"cross-process-contract\""))
        .unwrap();
    assert!(gate.contains("[ -x \"${AETHYME_CONTRACT_BIN:-}\" ]"));
    assert!(gate.contains("\"$AETHYME_CONTRACT_BIN\" broker check-contract"));
    // The fallback still builds from the worktree under test.
    assert!(gate.contains("cargo run --locked --quiet"));
    let gates = workflow("aethyme-gates.yml");
    let run = gates.find("      - name: Run all gates").unwrap();
    assert!(gates[run..].contains("AETHYME_CONTRACT_BIN: ${{ env.GATE_CACHE_DIR }}/debug/aethyme"));
}

/// Failed nextest output must survive later passing doc/example output. The
/// failure-only step adds diagnostics; it never changes gate selection/results.
#[test]
fn main_prints_complete_bounded_failure_logs_without_quiet_success_noise() {
    let gates = workflow("aethyme-gates.yml");
    let run = gates.find("      - name: Run all gates").unwrap();
    let diagnostic = gates
        .find("      - name: Show complete failed gate logs")
        .unwrap();
    let cleanup = gates
        .find("      - name: Keep only third-party artifacts")
        .unwrap();
    assert!(run < diagnostic && diagnostic < cleanup);
    let diagnostic = &gates[diagnostic..cleanup];
    assert!(diagnostic.contains("        if: failure()"));
    assert!(diagnostic.contains("        shell: bash"));
    assert!(diagnostic.contains("log_dir=.aethyme/logs/gates"));
    assert!(diagnostic.contains("-type f -name '*.fail-*.log' -print0"));
    assert!(diagnostic.contains("while IFS= read -r -d '' log; do"));
    assert!(diagnostic.contains("cat -- \"$log\""));
    assert!(diagnostic.contains("::stop-commands::$token"));
    assert!(diagnostic.contains("trap 'printf"));
    assert!(diagnostic.contains("-N16 -tx1 /dev/urandom"));
    assert!(!diagnostic.contains("tail ") && !diagnostic.contains("head "));
    assert!(!diagnostic.contains("continue-on-error"));
}

#[cfg(unix)]
fn failed_gate_log_script() -> String {
    let gates = workflow("aethyme-gates.yml");
    let diagnostic = gates
        .split("      - name: Show complete failed gate logs")
        .nth(1)
        .unwrap();
    block(diagnostic, "        run: |")
        .into_iter()
        .map(|line| line.strip_prefix("          ").unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(unix)]
#[test]
fn failed_gate_diagnostics_keep_an_early_failure_and_literal_log_filenames() {
    let root = tempfile::tempdir().unwrap();
    let logs = root.path().join(".aethyme/logs/gates");
    std::fs::create_dir_all(&logs).unwrap();
    let marker = "EARLY_WORKSPACE_FAILURE_MUST_SURVIVE";
    let contents = format!(
        "{marker}\n::error::untrusted annotation\n::stop-commands::attacker\n{}",
        "later doctest passed\n".repeat(100)
    );
    // Exercise NUL-delimited names and quoting, rather than a whitespace loop.
    std::fs::write(
        logs.join("cargo test\n::warning::quoted 'name'.fail-1.log"),
        &contents,
    )
    .unwrap();
    std::fs::write(
        logs.join("successful-gate.log"),
        "SUCCESS_LOG_MUST_STAY_QUIET",
    )
    .unwrap();
    let output = std::process::Command::new("bash")
        .args(["-c", &failed_gate_log_script()])
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains(&contents),
        "early failure or later context was omitted"
    );
    let mut lines = stdout.lines();
    let first = lines.next().unwrap();
    let token = first.strip_prefix("::stop-commands::").unwrap();
    assert!(token.starts_with("aethyme-"));
    assert_eq!(token.len(), "aethyme-".len() + 32);
    assert!(
        token["aethyme-".len()..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
    );
    assert_eq!(lines.next_back().unwrap(), format!("::{token}::"));
    let payload_start = stdout.find(marker).unwrap();
    let payload_end = stdout.rfind(&format!("::{token}::")).unwrap();
    assert!(payload_start > first.len() && payload_start < payload_end);
    assert!(stdout.contains("\n::warning::quoted 'name'.fail-1.log"));
    assert!(!stdout.contains("SUCCESS_LOG_MUST_STAY_QUIET"));
}

#[cfg(unix)]
#[test]
fn failed_gate_diagnostics_report_failure_before_log_creation() {
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new("bash")
        .args(["-c", &failed_gate_log_script()])
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("No broker gate logs")
    );
}

/// Main's Aethyme Gates skip a gate only when a dispatched OSS CI run of this
/// repository (the release lane starts one on its branch) passed both suites
/// on a byte-identical tree, and then only the gates those suites cover. Any
/// other gate, including one added later, runs. A push to main runs no
/// workspace suite in OSS CI, so it must never record a tested tree. The
/// artifact name only finds candidates; each is verified through the API
/// (`verify_tested_tree_run_trusts_the_api_not_the_artifact_name`).
#[test]
fn main_skips_only_the_gates_a_pr_run_tested_on_the_same_tree() {
    let oss = workflow("oss-ci.yml");
    // A dispatched run certifies a tree for main and the release, so nothing a
    // dispatcher chooses may weaken it: no inputs, no repository variables,
    // and every non-PR event runs the full suite.
    assert_eq!(
        block(&oss, "on:"),
        ["  workflow_dispatch:"],
        "workflow_dispatch must declare no inputs"
    );
    for line in oss
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
    {
        for toggle in ["inputs.", "inputs:", "vars.", "github.event.inputs"] {
            assert!(!line.contains(toggle), "{toggle} in oss-ci.yml: {line}");
        }
    }
    for job in [
        "  rust-tests-build:",
        "  rust-examples-doctests:",
        "  rust-tests:",
    ] {
        let condition = block(&oss, job)
            .into_iter()
            .find(|line| line.starts_with("    if:"))
            .unwrap();
        assert!(
            !condition.contains("inputs.") && !condition.contains("vars."),
            "{job} {condition}"
        );
    }
    let classify = block(&oss, "  classify_changes:");
    let forced = [
        "          EVENT_NAME: ${{ github.event_name }}",
        "          if [[ \"$EVENT_NAME\" != \"pull_request\" ]]; then",
        "            echo \"docs_fast=false\" >> \"$GITHUB_OUTPUT\"",
        "            echo \"performance_fast=false\" >> \"$GITHUB_OUTPUT\"",
        "            exit 0",
    ];
    let positions: Vec<usize> = forced
        .iter()
        .map(|wanted| {
            classify
                .iter()
                .position(|line| line == wanted)
                .unwrap_or_else(|| panic!("classify_changes is missing {wanted}"))
        })
        .collect();
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "{positions:?}"
    );
    let record = block(&oss, "  record-tested-tree:");
    let condition = record
        .iter()
        .find(|line| line.starts_with("    if:"))
        .unwrap();
    assert!(!condition.contains("'push'"), "{condition}");
    assert!(record.contains(&"    if: ${{ github.event_name == 'workflow_dispatch' && needs.classify_changes.result == 'success' && needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true' }}"));
    assert!(record.contains(&"    needs: [classify_changes, rust-tests, rust-examples-doctests]"));
    assert!(record.contains(&"          tree=\"$(git rev-parse 'HEAD^{tree}')\""));
    assert!(record.contains(&"          name: tested-tree-${{ env.TESTED_TREE }}"));

    let gates = workflow("aethyme-gates.yml");
    let lookup = block(&gates, "  tested-tree:");
    assert!(lookup.contains(&"          tree=\"$(git rev-parse 'HEAD^{tree}')\""));
    // Every candidate is verified against this commit; a refusal moves on, an
    // API error fails the lookup, and only a verified run is reported.
    assert!(lookup.contains(
        &"            if bash .github/scripts/verify-tested-tree-run.sh \"$candidate\" \"$commit\"; then"
    ));
    assert!(lookup.contains(&"              [ \"$status\" -eq 1 ] || exit \"$status\""));
    assert!(lookup.contains(&"              run=\"$candidate\""));
    assert_eq!(
        lookup
            .iter()
            .filter(|line| line.trim_start().starts_with("run=\""))
            .count(),
        2,
        "run is set only empty or to a verified candidate"
    );
    // An artifact uploaded by a fork's run never counts.
    assert!(
        lookup
            .iter()
            .any(|line| line.contains(".workflow_run.head_repository_id == $repo_id"))
    );
    let job = block(&gates, "  gates:");
    assert!(job.contains(&"          TESTED_BY_RUN: ${{ needs.tested-tree.outputs.run }}"));
    assert!(job.contains(
        &"          COVERED_BY_WORKSPACE_SUITE: \"cargo-test fast-guards workflow-contract gate-policy\""
    ));
    // The gates to run come from the manifest, not from a list in the workflow.
    // An assignment, so a failing manifest fails the step instead of running
    // no gate at all.
    assert!(job.iter().any(|line| {
        line.trim_start().starts_with("gates=\"$(")
            && line
                .contains("broker advanced gates manifest --json | jq -r '.manifest.gates[].name'")
    }));
    assert!(job.contains(&"          for gate in $gates; do"));
    assert!(
        job.contains(
            &"              \"$aethyme\" broker advanced gates run --all --only \"$gate\""
        )
    );

    // Every skipped gate must exist, and the contract gate, which reads the
    // merged PR's body, is never skipped.
    let policy = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(5)
            .unwrap()
            .join(".aethyme/gates.toml"),
    )
    .unwrap();
    for gate in [
        "cargo-test",
        "fast-guards",
        "workflow-contract",
        "gate-policy",
    ] {
        assert!(
            policy.contains(&format!("name = \"{gate}\"")),
            "{gate} is not a gate"
        );
    }
    assert!(
        !job.iter()
            .any(|line| line.contains("COVERED_BY_WORKSPACE_SUITE")
                && line.contains("cross-process-contract"))
    );
}

/// On main the cargo-test gate runs as jobs, because one runner spent 19m49 on
/// it with its CPUs saturated. A tree the pull-request suite tested already
/// counts as covered, so these jobs must be that suite: same commands, every
/// partition, and a verdict that fails when any part fails or is skipped. A
/// gate other than cargo-test still runs in the gates job.
#[test]
fn every_cargo_test_keeps_fixtures_out_of_the_hosts_worktree_root() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let config = std::fs::read_to_string(root.join(".cargo/config.toml")).unwrap();
    assert!(config.contains("AETHYME_TEST_CONTAIN_WORKTREES = \"1\""));
}

#[test]
fn test_shards_reuse_the_build_jobs_verified_nextest() {
    for (file, build_name, shard_name) in [
        ("oss-ci.yml", "  rust-tests-build:", "  rust-tests-shard:"),
        (
            "aethyme-gates.yml",
            "  cargo-test-build:",
            "  cargo-test-shard:",
        ),
    ] {
        let text = workflow(file);
        let build = block(&text, build_name).join("\n");
        let shard = block(&text, shard_name).join("\n");
        assert!(build.contains("timeout-minutes: 3"), "{file}");
        assert!(
            build.contains("steps.nextest_install.outcome == 'failure'"),
            "{file}"
        );
        assert!(build.contains("name: rust-tests-nextest"), "{file}");
        assert!(
            build.contains("sha256sum cargo-nextest > SHA256SUMS"),
            "{file}"
        );
        assert!(shard.contains("name: rust-tests-nextest"), "{file}");
        assert!(shard.contains("sha256sum --check SHA256SUMS"), "{file}");
        assert!(!shard.contains("taiki-e/install-action@"), "{file}");
    }
}

#[test]
fn the_cargo_test_jobs_run_the_pull_request_suite() {
    let run_lines = |text: &str, job: &str| -> Vec<String> {
        block(text, job)
            .iter()
            .filter(|line| line.trim_start().starts_with("run:"))
            .map(|line| line.trim().to_owned())
            .collect()
    };
    let oss = workflow("oss-ci.yml");
    let gates = workflow("aethyme-gates.yml");

    let oss_build = run_lines(&oss, "  rust-tests-build:");
    assert!(oss_build.iter().any(|line| line.contains("--archive")));
    assert_eq!(
        run_lines(&gates, "  cargo-test-build:")
            .iter()
            .filter(|line| !line.starts_with("run: |"))
            .collect::<Vec<_>>(),
        oss_build
            .iter()
            .filter(|line| {
                !line.starts_with("run: |")
                    && !line.contains("cargo fmt")
                    && !line.contains("rustup toolchain install")
            })
            .collect::<Vec<_>>(),
    );
    let examples = run_lines(&gates, "  cargo-test-examples-doctests:");
    assert_eq!(
        examples.iter().collect::<Vec<_>>(),
        run_lines(&oss, "  rust-examples-doctests:")
            .iter()
            .filter(|line| !line.contains("cargo fmt") && !line.contains("rustup toolchain install"))
            .collect::<Vec<_>>(),
    );

    // The matrix must name every partition its command divides the suite into.
    let shard = block(&gates, "  cargo-test-shard:");
    assert!(shard.contains(&"    needs: [tested-tree, cargo-test-build]"));
    assert!(shard.contains(&"      fail-fast: false"));
    assert!(shard.contains(&"        shard: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]"));
    // Check that the main shard uses the same full-suite command as the PR shard.
    let oss_shard: Vec<String> = run_lines(&oss, "  rust-tests-shard:")
        .into_iter()
        .filter(|line| line.contains("--from-archive"))
        .collect();
    assert_eq!(oss_shard.len(), 1);
    let command = oss_shard[0].strip_prefix("run: ").unwrap().replace(
        "plan:${{ matrix.shard }}/10\"",
        "hash:${{ matrix.shard }}/12\"",
    );
    let shard_lines: Vec<&str> = shard.iter().map(|line| line.trim()).collect();
    assert!(shard_lines.contains(&command.as_str()), "{command}");
    let selected = format!("{command} --selection \"$SELECTION\"");
    assert!(shard_lines.contains(&selected.as_str()), "{selected}");

    // Skipped when a pull-request run tested the tree or nothing changed.
    for job in ["  cargo-test-build:", "  cargo-test-examples-doctests:"] {
        assert!(
            block(&gates, job).contains(&"    if: ${{ needs.tested-tree.outputs.run == '' && needs.tested-tree.outputs.scope != 'none' }}"),
            "{job}"
        );
    }
    let verdict = block(&gates, "  cargo-test:");
    assert!(verdict.contains(&"    needs: [tested-tree, cargo-test-build, cargo-test-shard, cargo-test-examples-doctests]"));
    // The verdict runs whether this run's shards or a branch run on the same
    // tree ran the suite, so the full-suite record a release tag requires is
    // written either way; it still needs a successful tree lookup.
    assert!(
        verdict.contains(&"    if: ${{ !cancelled() && needs.tested-tree.result == 'success' }}")
    );
    assert!(verdict.contains(&"          TESTED_BY_RUN: ${{ needs.tested-tree.outputs.run }}"));
    // The verdict re-verifies the cited run itself before recording the suite.
    assert!(verdict.contains(&"          GH_TOKEN: ${{ github.token }}"));
    assert!(verdict.contains(
        &"            bash .github/scripts/verify-tested-tree-run.sh \"$TESTED_BY_RUN\" \"$(git rev-parse HEAD)\""
    ));
    // The release re-verifies it too, from this artifact's name.
    assert!(
        verdict.contains(&"          name: tested-by-run-${{ needs.tested-tree.outputs.run }}")
    );
    assert!(verdict.contains(&"            full|changed) [[ \"$BUILD\" == success && \"$SHARDS\" == success && \"$EXAMPLES\" == success ]] ;;"));
    // The record names the tree and the run that tested it.
    assert!(
        verdict
            .contains(&"          git rev-parse 'HEAD^{tree}' > \"$RUNNER_TEMP/full-suite/tree\"")
    );
    assert!(verdict.contains(
        &"          printf '%s\\n' \"$TESTED_BY_RUN\" > \"$RUNNER_TEMP/full-suite/tested-by-run\""
    ));

    // The gates job leaves out only the gates this suite runs in full, and
    // each one's test targets must be in that suite: none selects a package or
    // feature the workspace run would miss.
    let job = block(&gates, "  gates:");
    assert!(job.contains(
        &"            if [[ \" $COVERED_BY_WORKSPACE_SUITE \" != *\" $gate \"* ]]; then"
    ));
    let policy: toml::Value = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(5)
            .unwrap()
            .join(".aethyme/gates.toml"),
    )
    .unwrap()
    .parse()
    .unwrap();
    for name in ["fast-guards", "workflow-contract", "gate-policy"] {
        let command = policy["gate"]
            .as_array()
            .unwrap()
            .iter()
            .find(|gate| gate["name"].as_str() == Some(name))
            .and_then(|gate| gate["command"].as_str())
            .unwrap();
        assert!(command.contains("cargo test --locked"), "{name}: {command}");
        // `--profile local` names fast-guards' nextest profile (retries and
        // workers), not a Cargo build profile.
        let command = command.replace("--profile local", "");
        for excluded in [
            "--exclude",
            "--features",
            "--all-features",
            "--release",
            "--profile",
        ] {
            assert!(
                !command.contains(excluded),
                "{name} runs more than the suite: {command}"
            );
        }
    }

    // A required check matches by name, so a manual dispatch here must not be
    // able to satisfy one on the same commit.
    for name in block(&gates, "jobs:")
        .iter()
        .filter_map(|line| line.strip_prefix("    name: "))
    {
        assert!(
            ![
                "Rust lint (fmt, clippy)",
                "Rust workspace tests",
                "Rust examples and doctests",
                "Cross-process contract check",
            ]
            .contains(&name),
            "{name} is a required check's name"
        );
    }
}

/// The removal has never run on GitHub: every runner so far had 86 GiB free. Run
/// the step's own script against stand-ins for `df` and `sudo`.
#[cfg(unix)]
#[test]
fn the_disk_step_removes_toolchains_only_below_its_threshold() {
    use std::os::unix::fs::PermissionsExt;

    let gates = workflow("aethyme-gates.yml");
    let step = gates
        .split("      - name: Free runner disk when it is low")
        .nth(1)
        .unwrap();
    let script = block(step, "        run: |")
        .into_iter()
        .map(|line| line.strip_prefix("          ").unwrap())
        .collect::<Vec<_>>()
        .join("\n");

    let run = |free: &str| {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let log = root.path().join("sudo.log");
        for (name, body) in [
            ("df", format!("#!/bin/sh\nprintf 'Avail\\n {free}G\\n'\n")),
            (
                "sudo",
                format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display()),
            ),
        ] {
            let path = bin.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let output = std::process::Command::new("bash")
            .args(["-c", &script])
            .env("PATH", path)
            .env("GITHUB_WORKSPACE", root.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        std::fs::read_to_string(&log).unwrap_or_default()
    };

    assert_eq!(run("86"), "");
    assert_eq!(run("30"), "");
    let removed = run("29");
    for path in ["/usr/local/lib/android", "/opt/ghc", "/usr/share/dotnet"] {
        assert!(removed.contains(path), "{removed}");
    }
    assert!(removed.starts_with("rm -rf "), "{removed}");
}

/// Apple Silicon is tested weekly, and that run must be the whole workspace: until
/// 2026-10-06 it was `cargo test --workspace --examples`, which runs example
/// targets only.
#[test]
fn macos_weekly_runs_the_whole_workspace_suite() {
    let nightly = workflow("macos-nightly.yml");
    let job = block(&nightly, "  rust-tests-macos-full:");
    // The only run of the suite on Apple Silicon: the release's macOS tests
    // run on Intel Macs.
    // Weekly: it holds one of five Macs for two hours, and releases need them.
    assert!(job.contains(&"    if: ${{ github.event.schedule == '17 3 * * 0' || inputs.macos }}"));
    assert!(job.contains(&"    runs-on: macos-15"));
    assert!(job.contains(&"        run: ../scripts/test-like-ci.sh --full"));
    assert!(job.contains(&"        run: cargo test --locked --workspace --examples"));
    assert!(job.contains(&"        run: cargo test --locked --workspace --doc"));
    assert!(job.contains(&"        run: cargo build --locked --workspace --bins"));
}

/// The macOS suite is compiled on Linux by one action. A release restores what
/// only a run on main saves, so the cache warm-up uses the same action.
#[test]
fn macos_tests_compile_on_linux_with_a_warmed_cache() {
    let action = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(5)
            .unwrap()
            .join(".github/actions/build-macos-tests/action.yml"),
    )
    .unwrap();
    for part in [
        "mount --bind /home/runner/work /Users/runner/work",
        "CARGO_BUILD_TARGET: x86_64-apple-darwin",
        "CARGO_INCREMENTAL: \"1\"",
        "rustc-version-free-metadata.sh\"",
        "--require-hashes --only-binary :all:",
        "../scripts/test-like-ci.sh --archive \"$ARCHIVE\" --with-examples",
    ] {
        assert!(action.contains(part), "the action lacks {part}");
    }
    let warm = workflow("release-cache-warm.yml");
    let warm = block(&warm, "  warm-macos-tests:").join("\n");
    let release = workflow("macos-tests.yml");
    let build = block(&release, "  macos-tests-build:").join("\n");
    for job in [&warm, &build] {
        assert!(job.contains("runs-on: ubuntu-latest"));
        assert!(job.contains("uses: ./.github/actions/build-macos-tests"));
        // Build scripts embed the commit, so both see the whole history.
        assert!(job.contains("fetch-depth: 0"));
    }
    assert!(warm.contains("save-dependencies: \"true\""));
    assert!(!build.contains("save-dependencies"));
}

/// The fast gates, the suite and the builds all start with the run, so
/// publication is gated by what the publishing jobs need, not by what the
/// builds wait for.
#[test]
fn release_builds_overlap_the_gates_and_publication_requires_them() {
    let release = workflow("release.yml");
    for job in ["  build-macos-aarch64:", "  build:", "  build-windows:"] {
        let body = block(&release, job);
        assert!(
            !body
                .iter()
                .any(|line| line.trim_start().starts_with("needs:")),
            "{job} must not wait for the gates"
        );
        // Builds publish nothing: no secrets, no OIDC, no write scope, no
        // release upload; artifacts go to the workflow run only.
        for banned in [
            "secrets.",
            "id-token",
            "contents: write",
            "gh-release",
            "gh release",
            "cosign",
            "homebrew-tap",
        ] {
            assert!(
                !body.iter().any(|line| line.contains(banned)),
                "{job} must not use {banned}"
            );
        }
    }
    assert_eq!(
        block(&release, "permissions:"),
        ["  actions: read", "  contents: read"]
    );

    // Two-phase publication: macOS arm64 first, from the gates, the aarch64
    // darwin build and the macOS tests alone; the full release attaches the rest, with the signed
    // manifest, once every target is built and the macOS release exists.
    let publish_if =
        &"    if: ${{ success() && github.event_name == 'push' && github.ref_type == 'tag' }}";
    let macos_release = block(&release, "  release-macos:");
    assert!(macos_release.contains(
        &"    needs: [verify-release-source, fast-gates, cosign-installer-smoke, suite, build-macos-aarch64, macos-tests]"
    ));
    assert!(macos_release.contains(publish_if));
    assert!(
        !macos_release.iter().any(|line| line.contains("needs:")
            && (line.contains("build,")
                || line.contains("build-windows")
                || line.contains(", build]"))),
        "the macOS release must not wait for the Linux or Windows builds"
    );
    let attach = block(&release, "  release:");
    assert!(attach.contains(
        &"    needs: [verify-release-source, fast-gates, cosign-installer-smoke, suite, build-macos-aarch64, build, build-windows, release-macos]"
    ));
    assert!(attach.contains(publish_if));
    // Phase two still requires the complete set: four tarballs, the zip, and
    // the signed manifest.
    assert!(
        attach
            .iter()
            .any(|line| line.contains("test \"$tar_count\" = \"4\""))
    );
    for required in [
        "x86_64-unknown-linux-gnu.tar.gz",
        "aarch64-unknown-linux-gnu.tar.gz",
        "x86_64-unknown-linux-musl.tar.gz",
        "x86_64-pc-windows-msvc.zip",
        "x86_64-pc-windows-msvc.zip.sigstore.json",
        "release-manifest.json release-manifest.sigstore.json",
    ] {
        assert!(
            attach.iter().any(|line| line.contains(required)),
            "phase two must check that {required} is attached"
        );
    }
    // The darwin build is its own job (a matrix entry cannot be depended on,
    // and phase one must need the aarch64 build alone), and there is no Intel
    // Mac build anywhere.
    let aarch64_build = block(&release, "  build-macos-aarch64:").join("\n");
    assert!(aarch64_build.contains("take-macos-build.sh \"$RELEASE_TAG\" macos-archive"));
    assert!(aarch64_build.contains("name: aethyme-aarch64-apple-darwin"));
    assert!(!aarch64_build.contains("x86_64") && !aarch64_build.contains("matrix"));
    // Both runners build the same thing, publish nothing, and a machine that
    // is lost or missing does not stop the other one.
    let race = workflow("release-macos-build.yml");
    assert_eq!(block(&race, "permissions:"), ["  contents: read"]);
    assert!(race.contains("target: aarch64-apple-darwin"));
    assert!(race.contains("fail-fast: false"));
    assert!(race.contains("runner: [macos-15, macos-26-intel]"));
    assert!(race.contains("artifact: macos-archive-${{ matrix.runner }}"));
    assert!(!race.contains("secrets.") && !race.contains(": write"));
    for name in [
        "release.yml",
        "release-macos-build.yml",
        "release-cache-warm.yml",
    ] {
        assert!(!workflow(name).contains("x86_64-apple-darwin"), "{name}");
    }
    let phase_one = block(&release, "  release-macos:").join("\n");
    assert!(phase_one.contains("--name aethyme-aarch64-apple-darwin"));
    let linux_build = block(&release, "  build:").join("\n");
    assert!(!linux_build.contains("apple-darwin"));
    // A tag takes the Linux and Windows archives a `builds_only` dispatch made
    // on its commit, and builds what is missing. That dispatch does nothing else.
    for (job, steps) in [("  build:", 1), ("  build-windows:", 6)] {
        let body = block(&release, job).join("\n");
        assert!(body.contains("take-early-archive.sh \"$RELEASE_TAG\""));
        assert!(body.contains("id: early\n        if: ${{ github.ref_type == 'tag' }}"));
        let built = "if: ${{ steps.early.outputs.taken != 'true' }}";
        assert_eq!(body.matches(built).count(), steps, "{job}");
        assert!(!body.contains("!inputs.builds_only"), "{job}");
    }
    // The size check that runs before a tag exists (v0.8.301).
    let windows = block(&release, "  build-windows:").join("\n");
    assert!(windows.contains("check-release-size.sh"));
    for job in [
        "  fast-gates:",
        "  cosign-installer-smoke:",
        "  suite:",
        "  build-macos-aarch64:",
    ] {
        assert!(
            block(&release, job).contains(&"    if: ${{ !inputs.builds_only }}"),
            "{job}"
        );
    }
    let oss = workflow("oss-ci.yml");
    assert!(oss.contains("bash .github/scripts/test-take-early-archive.sh"));
    assert!(oss.contains("bash .github/scripts/test-mac-queue.sh"));
    // Every heavy job has a timeout, and no job asks for a larger runner.
    for job in [
        "  build-macos-aarch64:",
        "  build:",
        "  build-windows:",
        "  release-macos:",
        "  release:",
    ] {
        assert!(
            block(&release, job)
                .iter()
                .any(|line| line.trim_start().starts_with("timeout-minutes:")),
            "{job} needs a timeout"
        );
    }
    for line in release.lines().filter(|line| line.contains("runs-on:")) {
        for paid in [
            "xlarge", "-large", "-4-core", "-8-core", "-16-core", "-cores", "larger",
        ] {
            assert!(!line.contains(paid), "paid or larger runner: {line}");
        }
    }

    // The gates themselves start with the run and publish nothing.
    for job in [
        "  fast-gates:",
        "  cosign-installer-smoke:",
        "  suite:",
        "  verify-release-source:",
    ] {
        assert!(
            !block(&release, job)
                .iter()
                .any(|line| line.trim_start().starts_with("needs:")),
            "{job} must start with the run"
        );
    }
    // A failed fast gate takes the whole run down, including the suite, from a
    // job of its own: the gates hold no write scope.
    // The gates' steps live in release-fast-gates.yml, which release.yml calls
    // as its `fast-gates` job and a branch dispatch runs before the tag.
    let call = block(&release, "  fast-gates:").join("\n");
    assert!(call.contains("uses: ./.github/workflows/release-fast-gates.yml"));
    assert!(!call.contains("actions: write") && !call.contains("secrets"));
    let gates_file = workflow("release-fast-gates.yml");
    assert_eq!(
        block(&gates_file, "on:")
            .iter()
            .filter(|line| line.starts_with("  w"))
            .collect::<Vec<_>>(),
        [&"  workflow_call:", &"  workflow_dispatch:"],
        "the fast gates are callable and dispatchable on a branch, nothing else"
    );
    assert_eq!(block(&gates_file, "permissions:"), ["  contents: read"]);
    assert!(
        gates_file.contains("save-if: false") && !gates_file.contains("save-if: true"),
        "the fast gates restore caches and never write them"
    );
    let fast = block(&gates_file, "  fast-gates:").join("\n");
    assert!(fast.contains("fail-fast: true"));
    assert!(!fast.contains("actions: write") && !fast.contains("gh run cancel"));
    // Fail fast: one canceller per watched job, each needing only that job, so
    // the first failure cancels the run at once instead of after the slowest
    // job. A single canceller needing everything would wait for all of them.
    for watched in [
        "fast-gates",
        "cosign-installer-smoke",
        "suite",
        "verify-release-source",
        "build-macos-aarch64",
        "build",
        "build-windows",
    ] {
        let cancel = block(&release, &format!("  cancel-after-{watched}:")).join("\n");
        assert!(
            cancel.contains(&format!("needs: [{watched}]\n"))
                || cancel.contains(&format!("needs: [{watched}]")),
            "cancel-after-{watched} must need only {watched}"
        );
        assert!(cancel.contains("if: ${{ failure() }}"));
        assert!(cancel.contains("actions: write"));
        assert!(cancel.contains("gh run cancel \"$GITHUB_RUN_ID\""));
        assert_eq!(
            cancel.matches("needs:").count(),
            1,
            "cancel-after-{watched} must have a single needs line"
        );
        assert!(
            !cancel
                .lines()
                .any(|line| line.contains("needs:") && line.contains(',')),
            "cancel-after-{watched} must not wait for several jobs"
        );
    }
    assert!(!release.contains("cancel-on-failure:"));
    assert!(fast.contains("cargo fmt --all -- --check"));
    assert!(fast.contains("cargo clippy --locked --workspace --all-targets -- -D warnings"));
    let suite = block(&release, "  suite:").join("\n");
    // The limit includes the time the suite's jobs wait for a runner.
    assert!(suite.contains("    timeout-minutes: 180"));
    assert!(suite.contains("gh workflow run oss-ci.yml"));
    assert!(suite.contains("gh run cancel \"$run_id\""));
    // The run it waits for and cancels must be on the tagged commit.
    assert!(suite.contains("--json headSha --jq .headSha"));
    assert!(suite.contains("\"$head_sha\" != \"$GITHUB_SHA\""));
    // The gates of .aethyme/gates.toml that Aethyme Gates no longer runs for a
    // release run beside the others, at no cost in wall time.
    assert!(fast.contains("check: [fmt, clippy, guards, contract, eval]"));
    assert!(fast.contains(
        "-p aethyme-contract-check -- --base \"$BASE\" --committed --commit-messages --merged-pr"
    ));
    assert!(fast.contains("PYTHONPATH=src .venv/bin/python -m pytest -q tests"));
    // Dependencies come from the hash lock only, never an inline install.
    assert!(fast.contains("sh scripts/ensure-venv.sh"));
    assert!(!fast.contains("pip install"));
    assert!(fast.contains("sh scripts/test-knowledge-coverage.sh"));
    assert!(fast.contains("-m unittest -v scripts/test_verify_r9_acceptance.py"));
    assert!(fast.contains("-p test_knowledge_profiles.py"));

    let tap = block(&release, "  homebrew-tap:");
    assert!(tap.contains(&"    needs: [release]"));
    assert!(tap.iter().any(|line| {
        line.trim_start().starts_with("if:")
            && line.contains("github.event_name == 'push'")
            && line.contains("github.ref_type == 'tag'")
    }));

    // Only `release` and `homebrew-tap` write; any other job with write scope,
    // secrets or OIDC would publish without the gate.
    let mut job = String::new();
    for line in release.lines() {
        if line.starts_with("  ")
            && !line.starts_with("   ")
            && !line.trim_start().starts_with('#')
            && line.trim_end().ends_with(':')
        {
            job = line.trim().to_owned();
        }
        if !line.trim_start().starts_with('#')
            && (line.contains("contents: write")
                || line.contains("id-token")
                || line.contains("secrets."))
        {
            assert!(
                job == "release-macos:" || job == "release:" || job == "homebrew-tap:",
                "{job} must not publish"
            );
        }
        // Run-control scope is held by the jobs that dispatch or cancel a run.
        if !line.trim_start().starts_with('#') && line.contains("actions: write") {
            assert!(
                job == "suite:"
                    || job == "build-macos-aarch64:"
                    || job.starts_with("cancel-after-")
                    || job == "warm-caches-for-next-release:",
                "{job} must not hold actions: write"
            );
        }
    }
}

/// Every release tag runs the tests of Mac-specific code on macOS, and nothing
/// is published until they passed. The whole suite, with the commands of the
/// Linux shards, runs in the background through the same workflow, and a tag
/// stops while its newest verdict is red. Neither runs on pull requests or on
/// merges to main (each merge queued a ~55 minute run nobody read).
///
/// release.yml calls it after the release builds rather than both starting on
/// the tag push: on v0.8.185 its eight macOS jobs held the runners and a macOS
/// release build queued 27 minutes behind them.
#[test]
fn macos_tests_gate_releases_and_the_whole_suite_runs_in_the_background() {
    let run_lines = |text: &str, job: &str| -> Vec<String> {
        block(text, job)
            .iter()
            .filter(|line| line.trim_start().starts_with("run:"))
            .map(|line| line.trim().to_owned())
            .collect()
    };
    let macos = workflow("macos-tests.yml");
    let oss = workflow("oss-ci.yml");
    let triggers = block(&macos, "on:");
    assert_eq!(triggers.first(), Some(&"  workflow_call:"));
    assert_eq!(triggers.last(), Some(&"  workflow_dispatch:"));
    assert!(triggers.contains(&"        default: release"));
    let suite = workflow("macos-suite.yml");
    assert_eq!(
        block(&suite, "on:"),
        [
            "  schedule:",
            "    - cron: \"17 1 * * *\"",
            "  workflow_dispatch:"
        ]
    );
    assert!(suite.contains("    uses: ./.github/workflows/macos-tests.yml\n"));
    assert!(suite.contains("      coverage: whole\n"));
    // A lost runner is no verdict on the code: its job is rerun, once per run.
    let lost = block(&suite, "  rerun-lost:").join("\n");
    assert!(lost.contains("needs.whole-suite.result == 'failure' && github.run_attempt == 1"));
    assert!(lost.contains("gh workflow run rerun-unstarted-jobs.yml"));
    // The release calls it once the macOS build succeeded, never beside them nor
    // after one GitHub cancelled (its rerun waits for the run to end).
    let release = workflow("release.yml");
    let call = block(&release, "  macos-tests:");
    assert_eq!(
        call,
        [
            "    name: macOS tests",
            "    needs: [verify-release-source, fast-gates, suite, build-macos-aarch64]",
            "    if: ${{ success() && github.ref_type == 'tag' }}",
            "    permissions:",
            "      actions: read",
            "      contents: read",
            "    uses: ./.github/workflows/macos-tests.yml",
        ]
    );
    // Nothing is published before it passed: the first job that publishes needs
    // it, and every later one needs that job.
    for (job, needed) in [
        ("  release-macos:", "macos-tests"),
        ("  release:", "release-macos"),
        ("  homebrew-tap:", "release"),
    ] {
        let job_block = block(&release, job);
        let needs = job_block
            .iter()
            .find_map(|line| line.trim().strip_prefix("needs: "))
            .unwrap_or_else(|| panic!("{job} needs nothing"));
        assert!(
            needs
                .trim_matches(['[', ']'])
                .split(", ")
                .any(|name| name == needed),
            "{job} must need {needed}: {needs}"
        );
        assert!(
            !job_block.iter().any(|line| line.contains("always()")
                || line.contains("!cancelled()")
                || line.contains("failure()")),
            "{job} must not run after a failure"
        );
    }
    assert_eq!(block(&macos, "permissions:"), ["  contents: read"]);
    assert!(macos.contains(
        "  group: macos-tests-${{ inputs.coverage || 'release' }}-${{ github.ref }}\n  cancel-in-progress: true"
    ));
    assert!(!macos.contains("github.event."));

    // A lost shard report fails no shard (it stopped v0.8.293 after every test
    // had passed). The tests and the uploads the shards need still do.
    let report = &["Upload the shard report"][..];
    let install = &["Install cargo-nextest"][..];
    for (text, build, build_tolerant, shard, shard_tolerant) in [
        (
            &macos,
            "  macos-tests-build:",
            &[][..],
            "  macos-tests-shard:",
            &["Install cargo-nextest", "Upload the shard report"][..],
        ),
        (
            &oss,
            "  rust-tests-build:",
            install,
            "  rust-tests-shard:",
            report,
        ),
        (
            &workflow("aethyme-gates.yml"),
            "  cargo-test-build:",
            install,
            "  cargo-test-shard:",
            report,
        ),
    ] {
        for (job, tolerant) in [(shard, shard_tolerant), (build, build_tolerant)] {
            let job_block = block(text, job).join("\n");
            let found: Vec<&str> = job_block
                .split("      - name: ")
                .skip(1)
                .filter(|step| step.contains("\n        continue-on-error: true"))
                .filter_map(|step| step.lines().next())
                .collect();
            assert_eq!(found, tolerant, "{job}");
        }
    }

    let build = block(&macos, "  macos-tests-build:");

    // The shards: the Linux shard command, divided into as many parts as the
    // matrix names: five for the whole suite, all the Macs an account gets at
    // once, and three for a release, which leaves two for its builds.
    let shard = block(&macos, "  macos-tests-shard:");
    assert!(shard.contains(&"      fail-fast: false"));
    assert!(shard.contains(&"    runs-on: macos-26-intel"));
    assert!(shard.contains(
        &"        shard: ${{ fromJSON(inputs.coverage == 'whole' && '[1, 2, 3, 4, 5]' || '[1, 2, 3]') }}"
    ));
    assert!(shard.contains(&"          ln -s x86_64-apple-darwin/debug target/debug"));
    let oss_shard: Vec<String> = run_lines(&oss, "  rust-tests-shard:")
        .into_iter()
        .filter(|line| line.contains("--from-archive"))
        .collect();
    assert_eq!(oss_shard.len(), 1);
    let command = oss_shard[0].replace(
        "plan:${{ matrix.shard }}/10\"",
        "plan:${{ matrix.shard }}/5\"",
    );
    assert!(
        run_lines(&macos, "  macos-tests-shard:").contains(&command),
        "{command}"
    );

    // One of the two test steps runs, never both and never neither.
    let shard_text = shard.join("\n");
    assert!(
        shard_text.contains(
            "- name: Run workspace tests\n        if: ${{ inputs.coverage == 'whole' }}\n"
        )
    );
    assert!(shard_text.contains(
        "- name: Run the tests of Mac-specific code\n        if: ${{ inputs.coverage != 'whole' }}\n"
    ));
    assert!(
        shard_text
            .contains("selection=\"$(python3 ../../../.github/scripts/macos-specific-tests.py)\"")
    );
    assert!(
        shard_text
            .contains("--partition \"hash:${{ matrix.shard }}/3\" --selection \"$selection\"")
    );

    let verdict = block(&macos, "  macos-tests:");
    assert!(
        verdict.contains(&"    needs: [macos-tests-earlier, macos-tests-build, macos-tests-shard]")
    );

    // A tag takes the verdict of a run on the same commit from before it. Only
    // a tag looks for one, and only an answer skips the jobs that test.
    let earlier = block(&macos, "  macos-tests-earlier:");
    assert!(earlier.contains(&"        if: ${{ github.event_name == 'push' }}"));
    assert!(
        earlier.contains(
            &"        run: bash .github/scripts/find-macos-tests.sh >> \"$GITHUB_OUTPUT\""
        )
    );
    let reused = "    if: ${{ needs.macos-tests-earlier.outputs.run == '' }}";
    assert!(build.contains(&reused));
    assert!(oss.contains("bash .github/scripts/test-find-macos-tests.sh"));
    // A tag is refused while the whole suite is red, before the lookup.
    let position = |needle: &str| {
        earlier
            .iter()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("{needle}"))
    };
    assert!(position("check-macos-suite.sh") < position("find-macos-tests.sh"));
    assert!(oss.contains("bash .github/scripts/test-check-macos-suite.sh"));
    assert!(oss.contains("bash .github/scripts/test-macos-specific-tests.sh"));
    assert!(verdict.contains(&"          [[ \"$BUILD\" == success && \"$SHARDS\" == success ]]"));
}

#[test]
fn linux_nightly_publishes_workspace_coverage_without_a_threshold() {
    let nightly = workflow("macos-nightly.yml");
    assert_eq!(
        block(&nightly, "on:"),
        [
            "  schedule:",
            "    - cron: \"17 3 * * 1-6\"",
            "    - cron: \"17 3 * * 0\"",
            "  workflow_dispatch:",
            "    inputs:",
            "      macos:",
            "        description: Also run the suite on Apple Silicon",
            "        type: boolean",
            "        default: false",
        ]
    );

    let job = block(&nightly, "  rust-coverage-linux:");
    let job_text = job.join("\n");
    assert!(job_text.contains("runs-on: ubuntu-latest"));
    assert!(job_text.contains("tool: cargo-nextest@0.9.146"));
    // The shared harness builds and shares instrumented product binaries.
    // Clear old coverage before the harness; keep retries disabled here.
    let mut remaining = job_text.as_str();
    for command in [
        "cargo llvm-cov show-env --sh",
        "eval \"$coverage_environment\"",
        // One profile per process filled the runner's disk.
        "/rust-%16m.profraw\"",
        "cargo llvm-cov clean --workspace",
        "../scripts/test-like-ci.sh --full -- --retries 0",
        "cargo llvm-cov report --html --output-dir coverage/html",
    ] {
        let offset = remaining
            .find(command)
            .unwrap_or_else(|| panic!("missing or out-of-order coverage command: {command}"));
        remaining = &remaining[offset + command.len()..];
    }
    assert!(job_text.contains("cargo llvm-cov report --lcov --output-path coverage/lcov.info"));
    assert!(job_text.contains("GITHUB_STEP_SUMMARY"));
    assert!(job_text.contains("workspace-total"));
    assert!(job_text.contains("$i == \"crates\""));
    assert!(job_text.contains("total[crate] += file_total"));
    assert!(job_text.contains("covered[crate] += file_covered"));
    assert!(job_text.contains("packages/aethyme/rust/coverage/lcov.info"));
    assert!(job_text.contains("packages/aethyme/rust/coverage/html/"));
    assert!(job_text.contains("actions/upload-artifact@"));
    assert!(!job_text.contains("--fail-under"));
}

#[test]
fn duplicate_binary_suite_remains_available_manually() {
    let local = workflow("aethyme-local-tests.yml");
    assert_eq!(block(&local, "on:"), ["  workflow_dispatch:"]);
    let job = block(&local, "  binary-driven-tests:");
    assert!(job.contains(&"        run: cargo test --locked -p aethyme-cli -p aethyme-testkit"));
    assert!(job.contains(&"        run: cargo build --locked --quiet --bin aethyme --bin aethyme-engine-cli --bin aethyme-graph-index"));
    assert!(!job.iter().any(|line| line.trim_start().starts_with("if:")));
}

#[test]
fn product_proof_runs_on_main_and_falls_back_for_uncertain_or_full_prs() {
    let oss = workflow("oss-ci.yml");
    let product = block(&oss, "  product-path-no-python:");
    assert!(product.contains(&"    needs: classify_changes"));
    assert!(product.contains(&"    if: ${{ !cancelled() && (github.event_name != 'pull_request' || needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true')) }}"));
    assert!(
        product
            .iter()
            .any(|line| line.contains("aethyme deploy verify --repo ."))
    );
    assert!(
        product
            .iter()
            .any(|line| line.contains("aethyme verify-targets --repo ."))
    );
}

#[test]
fn docs_fast_lane_is_fail_closed_and_never_records_full_suite_coverage() {
    let oss = workflow("oss-ci.yml");
    let classifier = block(&oss, "  classify_changes:");
    assert!(classifier.contains(&"    outputs:"));
    assert!(classifier.contains(&"      docs_fast: ${{ steps.classify.outputs.docs_fast }}"));
    assert!(classifier.contains(&"      - name: Verify classifier controls"));
    assert!(classifier.contains(&"          bash .github/scripts/test-docs-fast-lane.sh"));
    assert!(classifier.contains(&"          bash .github/scripts/test-performance-fast-lane.sh"));
    assert!(classifier.contains(&"          EVENT_NAME: ${{ github.event_name }}"));
    assert!(
        classifier.contains(&"          PR_BASE_SHA: ${{ github.event.pull_request.base.sha }}")
    );
    assert!(classifier.contains(&"          EVENT_SHA: ${{ github.sha }}"));
    assert!(classifier.contains(&"          if [[ \"$EVENT_NAME\" != \"pull_request\" ]]; then"));
    assert!(classifier.contains(&"            echo \"docs_fast=false\" >> \"$GITHUB_OUTPUT\""));
    assert!(classifier.contains(&"              echo \"docs_fast=false\" >> \"$GITHUB_OUTPUT\""));
    assert!(classifier.contains(&"              exit 1"));

    assert!(
        classifier
            .contains(&"      performance_fast: ${{ steps.classify.outputs.performance_fast }}")
    );
    // Both classifiers must come from the trusted PR base. A classifier change
    // in this PR cannot grant itself permission to skip product coverage.
    for script in ["docs-fast-lane.sh", "performance-fast-lane.sh"] {
        assert!(classifier.iter().any(|line| {
            line.contains(&format!(
                "git show \"$PR_BASE_SHA:.github/scripts/{script}\""
            ))
        }));
    }
    assert!(classifier.contains(&"            true:true)"));

    let rust = block(&oss, "  rust-tests:");
    assert!(rust.contains(&"      - name: Run mirrored skill parity tests without Cargo"));
    assert!(rust.iter().any(|line| {
        line.contains("rustc --edition=2021 --test .github/scripts/skill-parity-harness.rs")
    }));
    let shard = block(&oss, "  rust-tests-shard:");
    assert!(shard.contains(&"      - name: Run workspace tests"));

    let examples = block(&oss, "  rust-examples-doctests:");
    assert!(examples.contains(&"      - name: Run example tests"));
    assert!(examples.contains(&"        run: cargo test --locked --workspace --examples"));
    assert!(examples.contains(&"      - name: Run doctests"));
    assert!(examples.contains(&"        run: cargo test --locked --workspace --doc"));

    let record = block(&oss, "  record-tested-tree:");
    assert!(record.contains(&"    needs: [classify_changes, rust-tests, rust-examples-doctests]"));
    assert!(record.contains(&"    if: ${{ github.event_name == 'workflow_dispatch' && needs.classify_changes.result == 'success' && needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true' }}"));

    let lint = block(&oss, "  lint:");
    assert!(lint.contains(&"    needs: classify_changes"));
    assert!(lint.contains(&"    if: ${{ !cancelled() && (github.event_name != 'pull_request' || needs.classify_changes.result != 'success' || (needs.classify_changes.outputs.docs_fast != 'true' && needs.classify_changes.outputs.performance_fast != 'true')) }}"));

    // These controls keep workflow classification tied to the shell
    // classifier's own fail-closed path cases. The required product proof and
    // full-suite checks run whenever classification is unavailable or false.
    let classifier_script = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(5)
            .unwrap()
            .join(".github/scripts/docs-fast-lane.sh"),
    )
    .unwrap();
    assert!(classifier_script.contains("select_full_suite"));
    assert!(classifier_script.contains("printf 'false\\n'"));
    assert!(classifier_script.contains("records > 0"));
}

#[test]
fn docs_gate_classifier_preserves_full_path_for_mixed_and_unknown_changes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let output = std::process::Command::new("bash")
        .arg(root.join("packages/aethyme/scripts/test-gate-docs-only.sh"))
        .current_dir(root)
        .env("AETHYME_SESSION_SCRATCH_DIR", scratch.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "classifier test failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// Branch coverage is measured on request, from validated crate names, and
/// reports even when a test fails without hiding that failure.
#[test]
fn branch_coverage_runs_on_request_and_reports_without_a_threshold() {
    let coverage = workflow("branch-coverage.yml");
    let triggers: Vec<_> = block(&coverage, "on:")
        .into_iter()
        .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
        .collect();
    assert_eq!(triggers, ["  workflow_dispatch:"]);
    assert_eq!(block(&coverage, "permissions:"), ["  contents: read"]);
    // The free-text input reaches the shell only through the environment.
    let uses: Vec<_> = coverage
        .lines()
        .filter(|line| line.contains("inputs.crates"))
        .map(str::trim)
        .collect();
    assert_eq!(
        uses,
        [
            "group: branch-coverage-${{ github.ref }}-${{ inputs.crates }}",
            "CRATES: ${{ inputs.crates }}"
        ]
    );
    assert!(coverage.contains("^aethyme-[a-z-]+$"));
    let shard_inputs = coverage
        .lines()
        .filter(|line| line.contains("inputs.shards"));
    assert_eq!(
        shard_inputs.map(str::trim).collect::<Vec<_>>(),
        ["SHARDS: ${{ inputs.shards }}"]
    );
    // A missing shard would make its lines look uncovered.
    assert!(coverage.contains("if [ \"${#reports[@]}\" -ne \"$SHARDS\" ]; then"));
    assert!(coverage.contains("../scripts/test-like-ci.sh --full -- --retries 0"));
    assert!(coverage.contains("uncovered-lines.py"));
    assert!(coverage.contains("if: steps.tests.outcome != 'success'"));
    assert!(!coverage.contains("--fail-under"));
}

#[test]
fn changed_workflows_have_read_only_permissions() {
    for name in [
        "oss-ci.yml",
        "aethyme-local-tests.yml",
        "release-prepare.yml",
    ] {
        assert_eq!(block(&workflow(name), "permissions:"), ["  contents: read"]);
    }
    // Release preparation renders a patch for the broker session to commit;
    // it runs only on request and never writes back.
    let prepare = workflow("release-prepare.yml");
    assert_eq!(block(&prepare, "on:"), ["  workflow_dispatch:"]);
    for write in ["git push", "git commit", "gh pr", "gh api"] {
        assert!(!prepare.contains(write), "release-prepare.yml runs {write}");
    }
    // The contract gate reads the merged PR's body on main; still read-only.
    assert_eq!(
        block(&workflow("aethyme-gates.yml"), "permissions:"),
        [
            "  contents: read",
            "  actions: read",
            "  pull-requests: read"
        ]
    );
}

#[test]
fn only_the_cache_saving_jobs_prune_superseded_cache_entries() {
    // Four jobs may write to Actions: three only to delete superseded cache
    // entries of main, one only to start the rerun workflow.
    assert!(!workflow("oss-ci.yml").contains("actions: write"));
    let warm = workflow("release-cache-warm.yml");
    assert_eq!(
        warm.lines()
            .filter(|line| line.trim() == "actions: write")
            .count(),
        4
    );
    let rerun = block(&warm, "  rerun-unstarted:");
    assert!(rerun.contains(&"      actions: write"));
    assert_eq!(
        rerun.iter().filter(|line| line.contains("run: ")).count(),
        1
    );
    assert!(rerun.join("\n").contains(
        "run: gh workflow run rerun-unstarted-jobs.yml --repo \"$GITHUB_REPOSITORY\" --ref \"$REF_NAME\" -f run_id=\"$GITHUB_RUN_ID\""
    ));
    // A rerun of the platform job must not start a second rerun workflow.
    assert!(rerun.join("\n").contains("github.run_attempt == 1"));
    // The result of a job without a runner is not one to rely on.
    assert!(rerun.iter().any(|line| line.trim()
        == "if: ${{ always() && github.event_name == 'workflow_dispatch' && github.run_attempt == 1 }}"));
    let caches = block(&warm, "  prune-dependency-caches:").join("\n");
    assert!(caches.contains("github.ref == 'refs/heads/main'"));
    assert!(caches.contains(
        "needs: [warm-release-linux, warm-release-platform, warm-fast-gates, warm-tests, warm-macos-tests]"
    ));
    assert!(caches.contains("run: bash .github/scripts/prune-older-rust-caches.sh"));
    let job = block(&warm, "  warm-tests:");
    assert!(job.contains(&"      actions: write"));
    let at = |step: &str| {
        job.iter()
            .position(|line| line.contains(step))
            .unwrap_or_else(|| panic!("missing step {step}"))
    };
    let save = at("Save test-build incremental state");
    let prune = at("Delete superseded test-build incremental entries");
    assert!(save < prune, "the entry to keep is saved first");
    let body = &job[prune..job.len().min(prune + 10)];
    assert!(
        body.iter()
            .any(|l| l.contains("github.ref == 'refs/heads/main'"))
    );
    assert!(body.iter().any(|l| l.trim() == "continue-on-error: true"));
    assert!(body.iter().any(|l| l.trim() == "KEEP_PREVIOUS: \"1\""));
    assert!(
        body.iter()
            .any(|l| l.contains("prune-superseded-caches.sh"))
    );
}

/// The test build's kept compile results fit any version and lockfile: every
/// job that saves or restores them compiles through the wrapper, under one key.
#[test]
fn kept_compile_results_survive_a_version_bump() {
    let key = "test-incremental-${{ runner.os }}-${{ hashFiles('rust-toolchain.toml', '.github/scripts/rustc-version-free-metadata.sh') }}-";
    let wrapper = "RUSTC_WORKSPACE_WRAPPER: ${{ github.workspace }}/.github/scripts/rustc-version-free-metadata.sh";
    for file in ["oss-ci.yml", "release-cache-warm.yml"] {
        let text = workflow(file);
        for line in text.lines().filter(|l| l.contains("test-incremental-${{")) {
            assert!(line.contains(key), "{file}: {line}");
        }
        let incremental = text.matches("CARGO_INCREMENTAL: \"1\"").count();
        assert_eq!(incremental, 1, "{file}");
        assert_eq!(text.matches(wrapper).count(), incremental, "{file}");
    }
}

#[test]
fn contract_gate_uses_broker_comparison_base_when_supplied() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let policy = std::fs::read_to_string(root.join(".aethyme/gates.toml")).unwrap();
    let gate = policy
        .split("[[gate]]")
        .find(|gate| gate.contains("name = \"cross-process-contract\""))
        .unwrap();
    let command = gate
        .lines()
        .find_map(|line| line.strip_prefix("command = '"))
        .unwrap();
    let setup = command.split(" && if [ -x").next().unwrap();
    let script = format!(
        "git() {{ case \"$1\" in merge-base) printf integration-base;; rev-parse) printf parent-base;; esac; }}; {setup}; printf '%s' \"$BASE\""
    );
    for (base, expected) in [
        (Some("verified-base"), "verified-base"),
        (None, "integration-base"),
    ] {
        let mut shell = std::process::Command::new("sh");
        shell.arg("-c").arg(&script);
        match base {
            Some(base) => {
                shell.env("AETHYME_GATE_BASE_COMMIT", base);
            }
            None => {
                shell.env_remove("AETHYME_GATE_BASE_COMMIT");
            }
        }
        let output = shell.output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
}

/// A contract decision accepted on a pull request must be accepted again on
/// its merge commit (PR #514 turned main red on 2026-10-04 because the gate
/// read only commit messages while the PR check read only the PR body).
#[test]
fn contract_check_reads_the_same_sources_on_prs_and_on_main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let policy = std::fs::read_to_string(root.join(".aethyme/gates.toml")).unwrap();
    let gate = policy
        .split("[[gate]]")
        .find(|gate| gate.contains("name = \"cross-process-contract\""))
        .unwrap();
    assert!(gate.contains("--commit-messages --merged-pr"), "{gate}");

    let pr_check = workflow("cross-process-contract.yml");
    let contract_env = block(&pr_check, "env:");
    let main_ci = workflow("oss-ci.yml");
    let main_env = block(&main_ci, "env:");
    assert!(main_env.contains(&"  CARGO_NET_RETRY: \"10\""));
    assert!(
        contract_env.contains(&"  CARGO_NET_RETRY: \"10\""),
        "the contract workflow must match the trusted cache warmer's environment fingerprint"
    );
    let contract_cache = block(&pr_check, "      - name: Cache Rust build");
    assert!(contract_cache.contains(&"          shared-key: rust-tests"));
    assert!(
        contract_cache.contains(&"          save-if: false"),
        "PR checks may restore the main cache but must not write shared compiler artifacts"
    );
    assert!(
        pr_check.contains(
            "if: github.event.action != 'edited' || github.event.changes.body || github.event.changes.base"
        ),
        "a retargeted PR is judged on a new diff, so a base change must rerun the check"
    );
    assert!(pr_check.contains("fetch-depth: 0"));
    assert!(pr_check.contains("ref: ${{ github.event.pull_request.head.sha }}"));
    assert!(pr_check.contains("BASE_REF: ${{ github.base_ref }}"));
    assert!(pr_check.contains("PR_HEAD_SHA: ${{ github.event.pull_request.head.sha }}"));
    assert!(pr_check.contains("git merge-base \"origin/${BASE_REF}\" \"${PR_HEAD_SHA}\""));
    assert!(pr_check.contains("--base \"$CONTRACT_BASE\""));
    let pr_check_step = pr_check
        .split("      - name: Run cross-process contract check")
        .nth(1)
        .unwrap();
    let run_script = block(pr_check_step, "        run: |").join("\n");
    assert!(run_script.contains("-p aethyme-contract-check --"));
    assert!(!run_script.contains("-p aethyme-cli"));
    assert!(
        !run_script.contains("${{"),
        "GitHub context values must enter the shell through env:"
    );
    assert!(pr_check.contains("--pr-body /tmp/pr-body.md \\\n            --commit-messages"));

    let gates = workflow("aethyme-gates.yml");
    let job = block(&gates, "  gates:");
    assert!(job.contains(&"          GH_TOKEN: ${{ github.token }}"));
}

#[test]
fn workflow_only_changes_run_this_contract() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let policy = std::fs::read_to_string(root.join(".aethyme/gates.toml")).unwrap();
    let gate = policy
        .split("[[gate]]")
        .find(|gate| gate.contains("name = \"workflow-contract\""))
        .unwrap();
    assert!(gate.contains("--test ci_validation"));
    assert!(gate.contains("triggers = [\".github/workflows/**\", \".github/actions/**\"]"));
}

/// `--print-selection` reports what `--changed` would test, which is what the
/// broker's local cargo-test gate runs. Drive the real script against a
/// throwaway repository so the selection is checked, not its spelling.
#[test]
#[cfg(unix)]
fn print_selection_reports_the_changed_selection_workspace_or_none() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let script = root.join("packages/aethyme/scripts/test-like-ci.sh");
    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };
    let writes = std::cell::Cell::new(0);
    let write = |path: &str| {
        writes.set(writes.get() + 1);
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("revision {}\n", writes.get())).unwrap();
    };
    git(&["init", "-q", "-b", "main"]);
    write("packages/aethyme/rust/crates/aethyme-graph-schema/src/lib.rs");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    git(&["branch", "base"]);
    let select = |base: &str| {
        let output = std::process::Command::new("bash")
            .arg(&script)
            .args(["--base", base, "--print-selection"])
            .current_dir(repo)
            .env_remove("CI")
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        )
    };
    let repository_files = "package(aethyme-testkit) | package(aethyme-cli) | binary_id(aethyme-broker::gate_policy) | (binary_id(aethyme-broker::it) & test(/^(certify_scaffold|config_formats|plugin_floor|review_routing)::/))";

    assert_eq!(select("base"), (Some(0), "none\n".to_string()));

    write("packages/aethyme/rust/crates/aethyme-graph-schema/src/lib.rs");
    git(&["commit", "-qam", "crate"]);
    assert_eq!(
        select("base"),
        (Some(0), "rdeps(aethyme-graph-schema)\n".to_string())
    );

    // Uncommitted and untracked repository files count too, once each, in
    // sorted path order.
    write("packages/aethyme/docs/guide.md");
    write("packages/aethyme/skills/aethyme/SKILL.md");
    assert_eq!(
        select("base"),
        (
            Some(0),
            format!("{repository_files} | rdeps(aethyme-graph-schema)\n")
        )
    );

    // The engine library is its own package inside the binary's directory.
    write("packages/aethyme/rust/crates/aethyme-engine/src/daemon.rs");
    write("packages/aethyme/rust/crates/aethyme-engine/build.rs");
    assert_eq!(
        select("base"),
        (
            Some(0),
            format!(
                "{repository_files} | rdeps(aethyme-engine) | rdeps(aethyme-engine-core) | rdeps(aethyme-graph-schema)\n"
            )
        )
    );

    write("packages/aethyme/rust/Cargo.lock");
    assert_eq!(select("base"), (Some(0), "workspace\n".to_string()));

    let (status, stdout) = select("no-such-ref");
    assert_eq!(status, Some(2));
    assert_eq!(stdout, "");
}

/// CI and local commands share coverage selection while using profiles
/// that fit their jobs. Workflows still require the explicit full CI profile;
/// local defaults stay bounded even when changed paths require workspace
/// coverage.
#[test]
fn ci_and_local_runs_share_one_test_command() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    for entry in std::fs::read_dir(root.join(".github/workflows")).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        for line in text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
        {
            assert!(
                !line.contains("cargo nextest run --locked --workspace --profile"),
                "{} runs nextest directly instead of test-like-ci.sh: {line}",
                path.display()
            );
        }
    }
    let script =
        std::fs::read_to_string(root.join("packages/aethyme/scripts/test-like-ci.sh")).unwrap();
    assert!(script.contains("cargo nextest run --locked"));
    assert!(script.contains("--profile ci"));
    assert!(script.contains("test_command=(cargo nextest run --locked"));
    assert!(script.contains("--no-tests fail"));
    assert!(script.contains("--profile local"));
    assert!(script.contains("selection=(-p \"$package\" --lib)"));
    assert!(
        script.contains("cargo build --locked --workspace --bins --jobs \"$local_build_jobs\"")
    );
    assert!(script.contains("export CARGO_BUILD_JOBS=\"$local_build_jobs\""));
    assert!(script.contains("coverage=workspace"));
    assert!(script.contains("Cargo.toml|Cargo.lock|.cargo/*"));
    assert!(script.contains("coverage=focused"));
    assert!(script.contains("AETHYME_TESTKIT_PREBUILT_BINS=1"));
    assert!(script.contains("unset AETHYME_TESTKIT_PREBUILT_BINS"));
    // CI splits --full across jobs: one archive build, then partitions of it
    // extracted over the same tree, so baked binary paths stay valid.
    assert!(script.contains(
        "cargo nextest archive --locked --workspace \"${targets[@]+\"${targets[@]}\"}\" --archive-file \"$archive_out\" --timings"
    ));
    assert!(script.contains(
        "--archive-file \"$archive_in\" --extract-to \"$rust\" --extract-overwrite --workspace-remap \"$rust\" --profile ci --no-tests fail"
    ));
    assert!(script.contains("test_command+=(--partition \"$partition\")"));
    // A plan shard is a filterset, which another filterset would widen.
    assert!(script.contains("nextest-shard-plan.py\" filter \"${partition#plan:}\""));
    assert!(script.contains("a plan: partition takes no --selection or nextest options"));
    // The full-coverage paths take product binaries from the test build; only
    // the bounded local profile still warms them separately.
    assert!(!script.contains("    cargo build --locked --workspace --bins\n"));
    assert!(!script.contains("--test-threads=1|--nocapture|--no-capture|-j1"));
    assert!(script.contains("|| status=$?"));
    assert!(script.contains("exit \"$status\""));
    assert!(script.contains("unset AETHYME_WORKTREE_ROOT AETHYME_HOST_STATE_DIR XDG_STATE_HOME"));

    let nextest =
        std::fs::read_to_string(root.join("packages/aethyme/rust/.config/nextest.toml")).unwrap();
    assert!(nextest.contains("[profile.local]"));
    assert!(nextest.contains("test-threads = 2"));
    assert!(nextest.contains("retries = 0"));
    assert!(nextest.contains("fail-fast = true"));
    assert!(nextest.contains("failure-output = \"final\""));
    assert!(nextest.contains("status-level = \"fail\""));
    assert!(nextest.contains("[profile.ci]"));
    assert!(nextest.contains("[profile.ci.junit]"));
}

#[test]
fn local_nextest_profile_kills_hung_tests_after_a_finite_deadline() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let source =
        std::fs::read_to_string(root.join("packages/aethyme/rust/.config/nextest.toml")).unwrap();
    let config: toml::Value = toml::from_str(&source).unwrap();
    let profiles = config["profile"].as_table().unwrap();

    let local = &profiles["local"];
    assert_eq!(local["test-threads"].as_integer(), Some(2));
    assert_eq!(local["retries"].as_integer(), Some(0));
    assert_eq!(local["fail-fast"].as_bool(), Some(true));
    assert_eq!(local["success-output"].as_str(), Some("never"));
    assert_eq!(local["failure-output"].as_str(), Some("final"));
    assert_eq!(local["slow-timeout"]["period"].as_str(), Some("60s"));
    assert_eq!(
        local["slow-timeout"]["terminate-after"].as_integer(),
        Some(5)
    );

    // Keep the CI profile's existing per-test bound while fixing the local
    // profile selected by the main gate.
    let ci = &profiles["ci"];
    assert_eq!(ci["retries"].as_integer(), Some(1));
    assert_eq!(ci["slow-timeout"]["period"].as_str(), Some("60s"));
    assert_eq!(ci["slow-timeout"]["terminate-after"].as_integer(), Some(5));
}

/// The pre-push tier runs the always-run suites, then the test modules the
/// change touches, cheapest first, within the budget; what the budget leaves
/// out is named for the push tier. A module with no recorded time is new and
/// always runs.
#[test]
fn prepush_selection_adds_touched_modules_cheapest_first_within_the_budget() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let script = root.join("packages/aethyme/scripts/prepush-selection.sh");
    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };
    let write = |path: &str| {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{}\n", path.display())).unwrap();
    };
    let workspace = repo.join("packages/aethyme/rust");
    let manifest = |relative: &str, contents: &str| {
        let path = workspace.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    };
    manifest(
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"crates/c\", \"crates/k\", \"crates/cli\", \"crates/cli/src/inner\"]\n",
    );
    manifest(
        "crates/c/Cargo.toml",
        "[package]\nname = \"c\"\nversion = \"0.1.0\"\nautotests = false\n\
         [[test]]\nname = \"it\"\n[[test]]\nname = \"own\"\n",
    );
    manifest("crates/c/src/lib.rs", "");
    manifest("crates/c/tests/it.rs", "");
    manifest("crates/c/tests/own.rs", "");
    manifest(
        "crates/k/Cargo.toml",
        "[package]\nname = \"k\"\nversion = \"0.1.0\"\n",
    );
    manifest("crates/k/src/lib.rs", "");
    manifest("crates/k/tests/lint.rs", "");
    manifest(
        "crates/cli/Cargo.toml",
        "[package]\nname = \"cli-package\"\nversion = \"0.1.0\"\n\
         [[bin]]\nname = \"worker\"\npath = \"src/main.rs\"\n",
    );
    manifest("crates/cli/src/main.rs", "fn main() {}");
    // A library package whose manifest sits beside its sources.
    manifest(
        "crates/cli/src/inner/Cargo.toml",
        "[package]\nname = \"inner\"\nversion = \"0.1.0\"\n[lib]\npath = \"lib.rs\"\n",
    );
    manifest("crates/cli/src/inner/lib.rs", "");
    let data = repo.join("data.json");
    std::fs::write(
        &data,
        r#"{
  "budget_seconds": 10,
  "always_binaries": ["k::lint", "removed::lint"],
  "always_modules": [{"binary": "c", "module": "hot", "failing_runs": 9}],
  "modules": {"k::lint a": 1, "c hot": 1, "c small": 2, "c big": 20, "c::it suite": 3, "c::own x": 1},
  "slow_tests": [{"binary": "k::lint", "test": "slow::one", "seconds": 9}, {"binary": "removed::test", "test": "slow", "seconds": 9}]
}"#,
    )
    .unwrap();
    git(&["init", "-q", "-b", "main"]);
    write("README.md");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    git(&["branch", "base"]);
    let select = |base: Option<&str>, verified: Option<&str>| {
        let mut command = std::process::Command::new("bash");
        command
            .arg(&script)
            .arg("--data")
            .arg(&data)
            .current_dir(repo);
        if let Some(base) = base {
            command.args(["--base", base]);
        }
        if let Some(verified) = verified {
            command.env("AETHYME_GATE_BASE_COMMIT", verified);
        } else {
            command.env_remove("AETHYME_GATE_BASE_COMMIT");
        }
        let output = command.output().unwrap();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let always = "binary_id(k::lint) | (binary_id(c) & test(/^hot(::|$)/))";
    // Tests slower than the data's threshold in CI run at push, never here.
    let slow = " & !((binary_id(k::lint) & test(=slow::one)))";

    // No change: the always-run suites alone.
    let (status, stdout, stderr) = select(Some("base"), None);
    assert_eq!(status, Some(0), "{stderr}");
    assert!(stderr.contains("historical binary no longer built: removed::lint"));
    assert!(stderr.contains("historical binary no longer built: removed::test"));
    assert_eq!(stdout, format!("({always}){slow}\n"));

    for path in [
        "src/small.rs",
        "src/big/mod.rs",
        "src/hot.rs",
        "src/lib.rs",
        "src/newmod.rs",
        "tests/suite.rs",
        "tests/own.rs",
        "tests/common/mod.rs",
    ] {
        write(&format!("packages/aethyme/rust/crates/c/{path}"));
    }
    write("docs/guide.md");
    let (status, stdout, stderr) = select(Some("base"), None);
    assert_eq!(status, Some(0), "{stderr}");
    // 2 s always-run + 0 (new) + 1 (own binary) + 2 (small) + 3 (suite) = 8 of
    // 10; big (20 s) does not fit. The crate root, shared test support and the
    // doc select nothing of their own, and hot already runs.
    assert_eq!(
        stdout,
        format!(
            "({always} | (binary_id(c) & test(/^newmod(::|$)/)) | binary_id(c::own) | (binary_id(c) & test(/^small(::|$)/)) | (binary_id(c::it) & test(/^suite(::|$)/))){slow}\n"
        )
    );
    assert!(
        stderr.contains("left to the push tier: c big (20 s)"),
        "{stderr}"
    );
    assert!(
        stderr.contains("selected 8 s of a 10 s budget, 4 changed module(s)"),
        "{stderr}"
    );

    // The fetched ref can move after the broker materializes a candidate.
    // Only the verified commit determines the diff inside a submit gate.
    git(&["add", "-A"]);
    git(&["commit", "-qm", "upstream changes"]);
    let upstream = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo)
        .output()
        .unwrap();
    let upstream = std::str::from_utf8(&upstream.stdout).unwrap().trim();
    write("packages/aethyme/rust/crates/cli/src/session.rs");
    write("packages/aethyme/rust/crates/cli/src/inner/deep.rs");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "candidate change"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let (status, stdout, stderr) = select(None, Some(upstream));
    assert_eq!(status, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        format!(
            "({always} | (binary_id(cli-package::bin/worker) & test(/^inner(::|$)/)) | (binary_id(cli-package::bin/worker) & test(/^session(::|$)/)) | (binary_id(inner) & test(/^deep(::|$)/))){slow}\n"
        )
    );

    // Without a merge base the always-run suites still run.
    let (status, stdout, stderr) = select(Some("no-such-ref"), None);
    assert_eq!(status, Some(0));
    assert_eq!(stdout, format!("({always}){slow}\n"));
    assert!(stderr.contains("no merge base"), "{stderr}");
}

/// Main and release verification must always run the whole workspace.
#[test]
fn main_always_tests_the_full_workspace() {
    let gates = workflow("aethyme-gates.yml");
    let tree = block(&gates, "  tested-tree:");
    assert!(tree.contains(&r#"          echo "scope=full" >> "$GITHUB_OUTPUT""#));
    assert!(tree.contains(&r#"          echo "selection=" >> "$GITHUB_OUTPUT""#));
    assert!(
        !tree
            .iter()
            .any(|line| line.contains("scope=changed") || line.contains("scope=none"))
    );
    let verdict = block(&gates, "  cargo-test:");
    assert!(verdict.contains(&"          name: full-suite"));
}

/// Every always-run entry names timed tests, so a renamed suite cannot drop
/// out of the pre-push tier unnoticed, and the guard suites the `fast-guards`
/// fallback runs stay in it.
#[test]
fn prepush_always_run_entries_name_timed_tests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let data: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("packages/aethyme/rust/.config/prepush-tests.json"))
            .unwrap(),
    )
    .unwrap();
    let modules = data["modules"].as_object().unwrap();
    let suite: f64 = modules.values().map(|v| v.as_f64().unwrap()).sum();
    let budget = data["budget_seconds"].as_f64().unwrap();
    assert!(
        budget > 0.0 && budget <= 0.2 * suite,
        "budget {budget} s of {suite} s"
    );
    let binaries: Vec<&str> = data["always_binaries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_str().unwrap())
        .collect();
    for binary in &binaries {
        assert!(
            modules
                .keys()
                .any(|key| key.starts_with(&format!("{binary} "))),
            "always-run binary {binary} has no timed tests"
        );
    }
    for entry in data["always_modules"].as_array().unwrap() {
        let key = format!(
            "{} {}",
            entry["binary"].as_str().unwrap(),
            entry["module"].as_str().unwrap()
        );
        assert!(
            modules.contains_key(&key),
            "always-run module {key} has no timed tests"
        );
    }
    for guard in [
        "aethyme-cli::help_snapshots",
        "aethyme-cli::help_surface",
        "aethyme-cli::help_everywhere",
        "aethyme-testkit::broker_discarded_results",
        "aethyme-testkit::deprecated_spelling_callers",
        "aethyme-testkit::docs_hygiene",
        "aethyme-testkit::no_eval_tuning",
        "aethyme-testkit::pr_template",
        "aethyme-testkit::grammar_provenance",
        "aethyme-broker::gate_policy",
    ] {
        assert!(binaries.contains(&guard), "{guard} is not always run");
    }
}

/// The `tested-tree-<tree>` artifact name proves nothing: any run on any branch
/// can upload one. The verifier accepts a cited run only on the API's word:
/// OSS CI, dispatched in this repository, successful, suite jobs successful,
/// head commit with the wanted tree. An API error is neither verdict.
#[cfg(unix)]
#[test]
fn verify_tested_tree_run_trusts_the_api_not_the_artifact_name() {
    use std::os::unix::fs::PermissionsExt;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let script = root.join(".github/scripts/verify-tested-tree-run.sh");
    let fixture = tempfile::tempdir().unwrap();
    let gh = fixture.path().join("gh");
    std::fs::write(
        &gh,
        r#"#!/usr/bin/env bash
case "$2" in
  */actions/runs/*/jobs*) [ -z "$JOBS_FAIL" ] || exit 1; printf '%s' "$JOBS" ;;
  */actions/runs/*) [ -z "$RUN_FAIL" ] || exit 1; printf '%s' "$RUN" ;;
  */git/commits/1111111111111111111111111111111111111111) printf '{"tree":{"sha":"%s"}}' "$RUN_TREE" ;;
  */git/commits/*) printf '{"tree":{"sha":"%s"}}' "$WANT_TREE" ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();

    let tree = "a".repeat(40);
    let run = |path: &str, event: &str, conclusion: &str, head_repo: &str| {
        serde_json::json!({
            "path": path, "event": event, "status": "completed", "conclusion": conclusion,
            "head_sha": "1".repeat(40),
            "repository": {"full_name": "owner/repo"},
            "head_repository": {"full_name": head_repo},
        })
        .to_string()
    };
    let good_run = run(
        ".github/workflows/oss-ci.yml",
        "workflow_dispatch",
        "success",
        "owner/repo",
    );
    // `hidden` jobs are counted in total_count but not listed on the page.
    let jobs_with = |shards: &[(&str, &str)], record: &str, hidden: usize| {
        let mut list = vec![
            serde_json::json!({"name": "Rust workspace tests (build)", "conclusion": "success"}),
            serde_json::json!({"name": "Rust workspace tests", "conclusion": "success"}),
            serde_json::json!({"name": "Rust examples and doctests", "conclusion": "success"}),
            serde_json::json!({"name": "Record the tested tree", "conclusion": record}),
        ];
        for (shard, conclusion) in shards {
            list.push(serde_json::json!({
                "name": format!("Rust workspace tests (shard {shard})"),
                "conclusion": conclusion,
            }));
        }
        let total = list.len() + hidden;
        serde_json::json!({"total_count": total, "jobs": list}).to_string()
    };
    let all_shards = [("1/3", "success"), ("2/3", "success"), ("3/3", "success")];
    let jobs = |shard2: &str, record: &str| {
        jobs_with(
            &[("1/3", "success"), ("2/3", shard2), ("3/3", "success")],
            record,
            0,
        )
    };
    let good_jobs = jobs_with(&all_shards, "success", 0);
    let other_tree = "b".repeat(40);
    let cases: Vec<(&str, String, String, &str, &str, i32, &str)> = vec![
        (
            "verified",
            good_run.clone(),
            good_jobs.clone(),
            &tree,
            "",
            0,
            "passed the workspace suite",
        ),
        (
            "other workflow",
            run(
                ".github/workflows/aethyme-gates.yml",
                "workflow_dispatch",
                "success",
                "owner/repo",
            ),
            good_jobs.clone(),
            &tree,
            "",
            1,
            "workflow is",
        ),
        (
            "pull_request",
            run(
                ".github/workflows/oss-ci.yml",
                "pull_request",
                "success",
                "owner/repo",
            ),
            good_jobs.clone(),
            &tree,
            "",
            1,
            "event is",
        ),
        (
            "push",
            run(
                ".github/workflows/oss-ci.yml",
                "push",
                "success",
                "owner/repo",
            ),
            good_jobs.clone(),
            &tree,
            "",
            1,
            "event is",
        ),
        (
            "failed run",
            run(
                ".github/workflows/oss-ci.yml",
                "workflow_dispatch",
                "failure",
                "owner/repo",
            ),
            good_jobs.clone(),
            &tree,
            "",
            1,
            "conclusion is",
        ),
        (
            "fork",
            run(
                ".github/workflows/oss-ci.yml",
                "workflow_dispatch",
                "success",
                "fork/repo",
            ),
            good_jobs.clone(),
            &tree,
            "",
            1,
            "head repository is",
        ),
        (
            "other tree",
            good_run.clone(),
            good_jobs.clone(),
            &other_tree,
            "",
            1,
            "it tested tree",
        ),
        (
            "failed shard",
            good_run.clone(),
            jobs("failure", "success"),
            &tree,
            "",
            1,
            "2 of 3 shards passed in 3 shard jobs",
        ),
        (
            "missing shard",
            good_run.clone(),
            jobs_with(&all_shards[..2], "success", 0),
            &tree,
            "",
            1,
            "2 of 3 shards passed in 2 shard jobs",
        ),
        (
            "duplicated shard",
            good_run.clone(),
            jobs_with(
                &[("1/3", "success"), ("1/3", "success"), ("3/3", "success")],
                "success",
                0,
            ),
            &tree,
            "",
            1,
            "shards passed in 3 shard jobs",
        ),
        (
            "mixed partition",
            good_run.clone(),
            jobs_with(&[("1/2", "success"), ("2/3", "success")], "success", 0),
            &tree,
            "",
            1,
            "disagree on the partition count",
        ),
        (
            "unparsed shard",
            good_run.clone(),
            jobs_with(&[("1 of 1", "success")], "success", 0),
            &tree,
            "",
            1,
            "not (shard N/M)",
        ),
        (
            "hidden page",
            good_run.clone(),
            jobs_with(&all_shards, "success", 1),
            &tree,
            "",
            1,
            "lists 7 of 8 jobs",
        ),
        (
            "skipped record",
            good_run.clone(),
            jobs("success", "skipped"),
            &tree,
            "",
            1,
            "Record the tested tree",
        ),
        (
            "api error",
            good_run.clone(),
            good_jobs.clone(),
            &tree,
            "1",
            2,
            "could not read run",
        ),
    ];
    for (name, run_json, jobs_json, run_tree, run_fail, code, expected) in cases {
        let output = std::process::Command::new("bash")
            .arg(&script)
            .arg("42")
            .arg("2".repeat(40))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    fixture.path().display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("GITHUB_REPOSITORY", "owner/repo")
            .env("RUN", run_json)
            .env("JOBS", jobs_json)
            .env("RUN_TREE", run_tree)
            .env("WANT_TREE", &tree)
            .env("RUN_FAIL", run_fail)
            .env("JOBS_FAIL", "")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(code), "{name}: {text}");
        assert!(text.contains(expected), "{name}: {text}");
    }
    // A run id or commit that is not well formed is a usage error.
    let output = std::process::Command::new("bash")
        .arg(&script)
        .arg("42; true")
        .arg("2".repeat(40))
        .env("GITHUB_REPOSITORY", "owner/repo")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}

/// A pushed commit or an edited PR body supersedes the contract check still
/// running for the same PR. The group lives on the job so a skipped job
/// (title-only edit) never joins it and cancels a real run.
#[test]
fn the_contract_check_cancels_superseded_runs_per_pull_request() {
    let text = workflow("cross-process-contract.yml");
    let job = text
        .split("  contract-check:")
        .nth(1)
        .expect("contract-check job");
    let job = job.split("    steps:").next().unwrap();
    assert!(
        job.contains(
            "group: ${{ github.workflow }}-${{ github.event.pull_request.number || github.ref }}"
        ),
        "the group is keyed on the PR number"
    );
    assert!(job.contains("cancel-in-progress: true"));
    assert!(
        !text.split("jobs:").next().unwrap().contains("concurrency:"),
        "a workflow-level group would let a skipped title edit cancel a real run"
    );
}

/// `rust-toolchain.toml` pins the toolchain, so a job that installs `stable`
/// makes its first cargo step download the pinned one (15-19 s per job on
/// 2026-11-28). Every oss-ci job that runs cargo installs the pin up front.
#[test]
fn oss_ci_installs_the_pinned_toolchain_not_stable() {
    let oss = workflow("oss-ci.yml");
    let setups = oss
        .matches("uses: ./.github/actions/setup-rust-toolchain")
        .count();
    assert_eq!(setups, 6, "six cargo jobs install the pinned toolchain");
    assert!(
        !oss.contains("run: rustup toolchain install"),
        "installs go through the cached composite action"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(5)
        .unwrap();
    let action =
        std::fs::read_to_string(root.join(".github/actions/setup-rust-toolchain/action.yml"))
            .expect("setup-rust-toolchain action");
    assert!(action.contains("hashFiles('rust-toolchain.toml')"));
    assert!(action.contains("rustup toolchain install --profile minimal --no-self-update"));
    assert_eq!(
        oss.matches("toolchain: stable").count(),
        1,
        "only the cargo-free parity job may install stable"
    );
}

/// Caches are warmed after a release, never on a schedule: platform builds run
/// only when a release is cut, and a tag's own caches are invisible to the
/// next release, so the release dispatches the warm-up on main. A push to main
/// runs two Linux jobs, and only when the lockfile or toolchain changes.
#[test]
fn release_caches_are_warmed_after_a_release_not_on_a_schedule() {
    let warm = workflow("release-cache-warm.yml");
    assert_eq!(
        block(&warm, "on:"),
        [
            "  push:",
            "    branches: [main]",
            "    paths:",
            "      - packages/aethyme/rust/Cargo.lock",
            "      - rust-toolchain.toml",
            "  workflow_dispatch:",
        ]
    );
    // Every other job needs a dispatch: no release or platform build on a push.
    for job in [
        "  warm-release-linux:",
        "  warm-release-platform:",
        "  warm-fast-gates:",
    ] {
        let dispatch_only = block(&warm, job).iter().any(|line| {
            *line == "    if: github.event_name == 'workflow_dispatch'"
                || line.starts_with("    if: ${{ github.event_name == 'workflow_dispatch' && ")
        });
        assert!(dispatch_only, "{job}");
    }
    assert_eq!(
        warm.lines()
            .filter(|line| line.starts_with("  warm-") && line.ends_with(':'))
            .count(),
        5,
        "a new warm-up job must say whether a push runs it"
    );
    // `warm-tests` and `warm-macos-tests` run on a push too, both on Linux.
    let macos = block(&warm, "  warm-macos-tests:");
    assert!(macos.contains(&"    runs-on: ubuntu-latest"));
    let tests = block(&warm, "  warm-tests:");
    assert!(tests.contains(&"    runs-on: ubuntu-latest"));
    assert!(tests.contains(&"        if: github.event_name == 'workflow_dispatch'"));
    assert!(tests.contains(&"          save-if: ${{ github.event_name == 'workflow_dispatch' }}"));
    assert!(!tests.iter().any(|line| line.contains("--profile ci")));
    let release = workflow("release.yml");
    let job = block(&release, "  warm-caches-for-next-release:").join("\n");
    assert!(job.contains("needs: [release]"));
    assert!(job.contains("github.event_name == 'push' && github.ref_type == 'tag'"));
    assert!(job.contains("gh workflow run release-cache-warm.yml"));
    assert!(job.contains("--ref main"));
    assert!(job.contains("actions: write"));
}
