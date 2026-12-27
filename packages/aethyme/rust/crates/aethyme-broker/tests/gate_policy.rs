//! Gate policy asserted against the live `.aethyme/gates.toml`.
//!
//! Every other gates suite in this crate writes its own fixture into a
//! temporary repository, so until this file existed nothing read the policy
//! the repository actually ships. That is the permissive shape `gates.toml`
//! already documents three times over: a gate that did not run is
//! indistinguishable from a gate that passed, and trigger lists are a
//! hand-maintained mirror of what the suites read, so they drift in one
//! direction only.
//!
//! These tests drive the broker's own loader and selector rather than a
//! re-implementation, because a second copy of the matcher would be one more
//! mirror to keep in sync. `parse_gates` compiles each trigger with a bare
//! `globset::Glob::new` and no normalization (`gates.rs`), so the
//! single-glob matcher built below is byte-identical to one member of the
//! set the broker compiles.

use aethyme_broker::{GATES_CONFIG_RELPATH, HostResourceKind, load_gates, select_gates};
use aethyme_testkit::repo_root;
use globset::Glob;
use std::fs;
use std::path::Path;
use std::process::Command;

/// Repository-relative paths Git tracks in the checkout under test.
///
/// `ls-files` is one of the subcommands the local `cto_bin` wrapper passes
/// straight through, so its bytes are the real Git's.
fn tracked_files(root: &Path) -> Vec<String> {
    let out = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()
        .expect("git ls-files runs");
    assert!(
        out.status.success(),
        "git ls-files failed in {}: {}",
        root.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("tracked paths are utf-8")
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The gate config is itself source: editing it changes which gates run.
///
/// With no trigger naming it, an entry that rewrites gate policy selects
/// only the always-on gates — so the very gate being weakened never runs to
/// object, and the entry auto-promotes. Found 2026-09-13, one day after the
/// same shape was found for `.github/workflows/**`.
#[test]
fn installer_and_pilot_scripts_select_their_narrow_contract_gate() {
    let gates = load_gates(&repo_root()).unwrap();
    for path in [
        "install.sh",
        "scripts/pilot-report.jq",
        "scripts/pilot-compare.jq",
    ] {
        let selected = select_gates(&gates, &[path.to_string()]);
        assert_eq!(selected.len(), 1, "{path}: {selected:?}");
        assert_eq!(selected[0].gate.name, "local-preflight");
        let contract = gates
            .iter()
            .find(|gate| gate.name == "script-contract")
            .expect("GitHub build retains the script contract gate");
        assert!(contract.explicit_only);
        assert!(
            contract
                .command
                .contains("--test release_contract installer_")
        );
        assert!(contract.command.contains("--test pilot_report"));
    }
}

#[test]
fn gate_policy_changes_select_a_triggered_gate() {
    let root = repo_root();
    let gates = load_gates(&root).expect("the shipped gates.toml parses");
    let selected = select_gates(&gates, &[GATES_CONFIG_RELPATH.to_string()]);

    // An always-on gate reports `triggered_by: None`. It selects on every
    // diff and therefore proves nothing about this path in particular.
    let triggered: Vec<&str> = selected
        .iter()
        .filter(|selection| selection.triggered_by.is_some())
        .map(|selection| selection.gate.name.as_str())
        .collect();

    assert!(
        !triggered.is_empty(),
        "{GATES_CONFIG_RELPATH} matches no gate trigger, so an entry that edits gate \
         policy runs only the always-on gates. Add it to the triggers of a gate whose \
         suites read it."
    );
}

#[test]
fn eval_gate_installs_only_the_hash_locked_dependencies() {
    const LOCK: &str = "packages/aethyme-eval/requirements-dev.txt";
    const PIN: &str = "pytest==9.1.1";

    let root = repo_root();
    let gates = load_gates(&root).expect("the shipped gates.toml parses");
    let gate = gates
        .iter()
        .find(|gate| gate.name == "pytest-aethyme-eval")
        .expect("the eval gate is configured");
    assert!(gate.command.contains("sh scripts/ensure-venv.sh"));
    assert!(!gate.command.contains("pip install"));

    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    let script = read("packages/aethyme-eval/scripts/ensure-venv.sh");
    let installs: Vec<&str> = script
        .lines()
        .filter(|line| line.contains("pip install"))
        .collect();
    assert_eq!(installs.len(), 1, "one install site: {installs:?}");
    assert!(installs[0].contains("--require-hashes -r \"$lock\""));
    assert!(script.contains("lock=requirements-dev.txt"));

    // Every requirement is exact and hashed, and pytest agrees with pyproject.
    let lock = read(LOCK).replace("\\\n", " ");
    let requirements: Vec<&str> = lock
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .collect();
    for requirement in &requirements {
        assert!(
            requirement.contains("==") && requirement.contains("--hash=sha256:"),
            "unlocked requirement: {requirement}"
        );
    }
    assert!(requirements.iter().any(|line| line.starts_with(PIN)));
    assert!(read("packages/aethyme-eval/pyproject.toml").contains(&format!("\"{PIN}\"")));

    // The version lives in the lock, not the command, so a changed lock must
    // move the tree hash cached verdicts are keyed on: tracked and covered by a trigger.
    let tracked = Command::new("git")
        .args(["ls-files", "--error-unmatch", LOCK])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(tracked.status.success(), "{LOCK} must be tracked");
    // `select_gates` skips explicit-only gates, so read the triggers directly.
    assert!(
        gate.triggers
            .iter()
            .any(|trigger| Glob::new(trigger).unwrap().compile_matcher().is_match(LOCK)),
        "{LOCK} must match a trigger of the eval gate"
    );
}

#[test]
fn cross_process_contract_uses_load_admission_despite_its_low_cost() {
    let gates = load_gates(&repo_root()).expect("the shipped gates.toml parses");
    let gate = gates
        .iter()
        .find(|gate| gate.name == "cross-process-contract")
        .expect("the cross-process contract gate is configured");

    assert_eq!(
        gate.cost, 1,
        "the gate's cost should not be raised just to admit by load"
    );
    assert_eq!(
        gate.max_load_per_cpu,
        Some(3.0),
        "the gate should wait for load to fall below 3 per CPU before starting"
    );
}

/// Routine Rust submissions keep cheap guards while main CI owns the full suite.
#[test]
fn routine_rust_changes_select_fast_guards_and_main_runs_workspace_tests() {
    let root = repo_root();
    let gates = load_gates(&root).unwrap();
    for path in [
        "packages/aethyme/rust/crates/aethyme-broker/src/git.rs",
        ".aethyme/gates.toml",
    ] {
        let selected = select_gates(&gates, &[path.to_string()]);
        assert_eq!(selected.len(), 1, "{path}: {selected:?}");
        assert_eq!(selected[0].gate.name, "local-preflight");
        assert!(!selected[0].gate.command.contains("cargo build"));
        assert!(!selected[0].gate.command.contains("cargo test"));
        assert!(selected[0].gate.resources.is_empty());
        assert!(selected[0].gate.managed_cache.is_none());
    }
    for gate in gates.iter().filter(|gate| gate.name != "local-preflight") {
        assert!(
            gate.explicit_only,
            "{} must run in GitHub build CI",
            gate.name
        );
    }
    let workflow = fs::read_to_string(root.join(".github/workflows/aethyme-gates.yml")).unwrap();
    // Heavy suites run by dispatch (a release's suite is the OSS CI run that
    // release.yml dispatches), not on merges or tags.
    assert!(!workflow.contains("tags: [\"v*\"]"));
    assert!(!workflow.contains("branches: [\"main\", \"master\"]"));
    assert!(workflow.contains("cargo-test-shard:"));
    assert!(workflow.contains("cargo-test-examples-doctests:"));
}

/// The guard suites `fast-guards` runs. Each one also runs under
/// `cargo-test`; the gate exists so their failure arrives in seconds rather
/// than after the whole workspace suite.
const FAST_GUARD_SUITES: &[&str] = &[
    "help_snapshots",
    "help_surface",
    "help_everywhere",
    "broker_discarded_results",
    "deprecated_spelling_callers",
    "docs_hygiene",
    "no_eval_tuning",
    "pr_template",
    "grammar_provenance",
    "gate_policy",
];

/// A release fails on a guard suite within minutes only if the release run's
/// fast gate runs every suite the local `fast-guards` gate does.
#[test]
fn release_fast_gate_runs_every_fast_guard_suite() {
    let workflow = fs::read_to_string(repo_root().join(".github/workflows/release-fast-gates.yml"))
        .expect("release-fast-gates.yml is readable");
    let step = workflow
        .split("- name: Run the guard suites")
        .nth(1)
        .and_then(|tail| tail.split("\n      - name:").next())
        .expect("release-fast-gates.yml has a guard-suite step");
    for suite in FAST_GUARD_SUITES {
        assert!(
            step.contains(&format!("--test {suite}")),
            "release fast gate does not run {suite}"
        );
    }
}

/// `fast-guards` must run, and run first, on every diff that runs
/// `cargo-test`. Gates run cheap-first and stop at the first failure, so a
/// lower cost is what puts the seconds-long guards ahead of the ~10-minute
/// workspace suite; a trigger `cargo-test` has and `fast-guards` lacks is a
/// path on which a guard failure is again found only at the end.
///
/// Its cost must also stay above 1: the pre-commit hook runs every gate of
/// cost 1 or less, and a Cargo build does not belong at commit time.
#[test]
fn fast_guards_precede_cargo_test_on_every_path_it_covers() {
    let gates = load_gates(&repo_root()).expect("the shipped gates.toml parses");
    let find = |name: &str| {
        gates
            .iter()
            .find(|gate| gate.name == name)
            .unwrap_or_else(|| panic!("gates.toml has no {name:?} gate"))
    };
    let fast = find("fast-guards");
    assert!(
        !fast.cache,
        "fast-guards selection depends on the comparison commit"
    );
    assert!(!fast.command.contains("aethyme/integration"));
    let full = find("cargo-test");

    assert!(
        fast.cost > 1 && fast.cost < full.cost,
        "fast-guards cost {} must be above the pre-commit ceiling (1) and below \
         cargo-test's {}",
        fast.cost,
        full.cost
    );
    let missing: Vec<&str> = full
        .triggers
        .iter()
        .filter(|trigger| !fast.triggers.contains(trigger))
        .map(String::as_str)
        .collect();
    assert!(
        missing.is_empty(),
        "cargo-test triggers missing from fast-guards: {missing:?}"
    );
    // The pre-push tier: format, compile every test target, and run the
    // selected tests (`prepush-selection.sh`) when nextest is installed.
    for step in [
        "cargo fmt --all --check",
        "packages/aethyme/scripts/prepush-selection.sh",
        "cargo nextest run --locked --workspace --profile local",
        "-E \"$sel\"",
    ] {
        assert!(
            fast.command.contains(step),
            "fast-guards does not run {step:?}"
        );
    }
    for suite in FAST_GUARD_SUITES {
        assert!(
            fast.command.contains(&format!("--test {suite} "))
                || fast.command.contains(&format!("--test {suite};"))
                || fast.command.ends_with(&format!("--test {suite}")),
            "fast-guards does not run {suite}"
        );
    }
    // Same cache and build flags as cargo-test, so the artifacts fast-guards
    // builds are the ones cargo-test reuses instead of a second build.
    let cache = |gate: &aethyme_broker::Gate| {
        gate.managed_cache
            .as_ref()
            .map(|cache| (cache.key.clone(), cache.max_bytes))
    };
    assert_eq!(
        cache(fast),
        cache(full),
        "fast-guards must share cargo-test's cache"
    );
    let prefix = |command: &str| command.split(" && ").next().unwrap_or_default().to_string();
    assert_eq!(
        prefix(&fast.command),
        prefix(&full.command),
        "fast-guards must build with cargo-test's environment"
    );
}

/// A trigger glob that matches nothing fails silently: selection keeps
/// working and one gate simply stops being reachable by the path it was
/// written for. The retired `pytest-local` gate's `src/**` outlived `src/`
/// exactly this way, which is why the surviving triggers each name the suite
/// that reads them.
#[test]
fn every_trigger_glob_matches_a_tracked_file() {
    let root = repo_root();
    let gates = load_gates(&root).expect("the shipped gates.toml parses");
    let tracked = tracked_files(&root);
    assert!(
        !tracked.is_empty(),
        "no tracked files under {}",
        root.display()
    );

    let mut dead = Vec::new();
    for gate in &gates {
        for trigger in &gate.triggers {
            let matcher = Glob::new(trigger)
                .unwrap_or_else(|err| panic!("gate {}: bad glob {trigger:?}: {err}", gate.name))
                .compile_matcher();
            if !tracked.iter().any(|path| matcher.is_match(path)) {
                dead.push(format!("{} -> {trigger}", gate.name));
            }
        }
    }

    assert!(
        dead.is_empty(),
        "trigger glob(s) match no tracked file, so the gate is unreachable by the path \
         it was written for: {dead:?}"
    );
}

#[test]
#[cfg(unix)]
fn eval_gate_rebuilds_the_venv_only_when_the_lock_changes() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let eval = root.join("packages/aethyme-eval");
    fs::create_dir_all(eval.join("scripts")).unwrap();
    for file in ["scripts/ensure-venv.sh", "requirements-dev.txt"] {
        fs::copy(
            repo_root().join("packages/aethyme-eval").join(file),
            eval.join(file),
        )
        .unwrap();
    }
    // `python3 -m venv --clear .venv` yields an interpreter that records what
    // it is asked to do and rejects an install that does not require hashes.
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let python3 = bin.join("python3");
    fs::write(
        &python3,
        r#"#!/bin/sh
set -eu
test "$*" = '-m venv --clear .venv'
printf 'venv\n' >> "$MOCK_EVENTS"
rm -rf .venv
mkdir -p .venv/bin
cat > .venv/bin/python <<'PYTHON'
#!/bin/sh
case "$*" in
  "-c ") ;;
  "-m pip install "*"--require-hashes -r requirements-dev.txt") printf 'install\n' >> "$MOCK_EVENTS" ;;
  "-m pytest "*) printf 'test\n' >> "$MOCK_EVENTS" ;;
  *) exit 91 ;;
esac
PYTHON
chmod +x .venv/bin/python
"#,
    )
    .unwrap();
    fs::set_permissions(&python3, fs::Permissions::from_mode(0o700)).unwrap();
    // A warm `.venv` symlink with no stamp: it is replaced, its target kept.
    let shared = root.join("shared-venv");
    fs::create_dir(&shared).unwrap();
    fs::write(shared.join("keep"), "").unwrap();
    std::os::unix::fs::symlink(&shared, eval.join(".venv")).unwrap();
    let events = root.join("events");
    let gate = load_gates(&repo_root())
        .unwrap()
        .into_iter()
        .find(|gate| gate.name == "pytest-aethyme-eval")
        .unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    for (change_lock, expected) in [
        (false, "venv\ninstall\ntest\n"),
        (false, "install\ntest\n"),
        (true, "venv\ninstall\ntest\n"),
    ] {
        if change_lock {
            let lock = eval.join("requirements-dev.txt");
            let text = fs::read_to_string(&lock).unwrap();
            fs::write(&lock, format!("{text}# changed\n")).unwrap();
        }
        fs::write(&events, "").unwrap();
        let output = Command::new("/bin/sh")
            .args(["-c", &gate.command])
            .current_dir(root)
            .env("PATH", &path)
            .env("MOCK_EVENTS", &events)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(fs::read_to_string(&events).unwrap(), expected);
    }
    assert!(shared.join("keep").exists(), "the link target was emptied");
}

/// A host dedicated to the gates raises every Rust gate's bounds through their own
/// settings. Generic Cargo and nextest variables still cannot raise them.
#[test]
#[cfg(unix)]
fn only_the_gate_settings_raise_the_rust_gate_workers() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let cargo = bin.join("cargo");
    fs::write(
        &cargo,
        "#!/bin/sh\nprintf '%s\\t%s\\t%s\\t%s\\n' \"$CARGO_BUILD_JOBS\" \"$RUST_TEST_THREADS\" \"$NEXTEST_TEST_THREADS\" \"$*\" >> \"$MOCK_EVENTS\"\n",
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
    let git = bin.join("git");
    fs::write(
        &git,
        "#!/bin/sh\nprintf '0000000000000000000000000000000000000000\\n'\n",
    )
    .unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
    // fast-guards asks the shipped selector for its tests; this fixture has
    // no checkout, so a stand-in answers with a fixed filterset.
    let selector = root.join("packages/aethyme/scripts/prepush-selection.sh");
    fs::create_dir_all(selector.parent().unwrap()).unwrap();
    fs::write(&selector, "#!/bin/sh\necho 'binary_id(stub)'\n").unwrap();
    fs::set_permissions(&selector, fs::Permissions::from_mode(0o700)).unwrap();
    let events = root.join("events");
    let gates = load_gates(&repo_root()).unwrap();
    let run = |name: &str, settings: &[(&str, &str)]| {
        fs::write(&events, "").unwrap();
        let gate = gates.iter().find(|gate| gate.name == name).unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", &gate.command])
            .current_dir(root)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("AETHYME_GATE_CACHE_DIR", root.join("cache"))
            // The main-branch gate job sets these for its own run, and the
            // broker sets the idle count for every gate, including this one.
            .env_remove("AETHYME_GATE_BUILD_JOBS")
            .env_remove("AETHYME_GATE_TEST_THREADS")
            .env_remove("AETHYME_GATE_IDLE_CPUS")
            .env("CARGO_BUILD_JOBS", "99")
            .env("RUST_TEST_THREADS", "99")
            .env("NEXTEST_TEST_THREADS", "99")
            .env("MOCK_EVENTS", &events);
        for (name, value) in settings {
            command.env(name, value);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        fs::read_to_string(&events).unwrap()
    };
    let dedicated = [
        ("AETHYME_GATE_BUILD_JOBS", "4"),
        ("AETHYME_GATE_TEST_THREADS", "4"),
    ];

    let raised = run("cargo-test", &dedicated);
    assert!(raised.contains("--build-jobs 4"));
    let bounded = run("cargo-test", &[]);
    assert!(bounded.contains("--build-jobs 1"));

    for name in [
        "fast-guards",
        "cargo-test",
        "script-contract",
        "workflow-contract",
        "gate-policy",
        "cross-process-contract",
    ] {
        let raised = run(name, &dedicated);
        assert!(!raised.is_empty(), "{name} must execute Cargo");
        assert!(
            raised.lines().all(|line| line.starts_with("4\t4\t4\t")),
            "{name} ignored the gate settings: {raised}"
        );
        let bounded = run(name, &[]);
        assert!(
            bounded.lines().all(|line| line.starts_with("1\t2\t2\t")),
            "{name} inherited unbounded workers: {bounded}"
        );
        // The broker's idle count sizes every Rust gate within the
        // repository's bounds: 2-8 test workers, half as many build jobs
        // within 1-4. A value that is not a count is treated as no capacity.
        for (idle, expected) in [
            ("10", "4\t8\t8\t"),
            ("6", "3\t6\t6\t"),
            ("3", "1\t3\t3\t"),
            ("1", "1\t2\t2\t"),
            ("0", "1\t2\t2\t"),
            ("64", "4\t8\t8\t"),
            ("123456", "4\t8\t8\t"),
            ("", "1\t2\t2\t"),
            ("-4", "1\t2\t2\t"),
            ("8; echo pwned", "1\t2\t2\t"),
        ] {
            let sized = run(name, &[("AETHYME_GATE_IDLE_CPUS", idle)]);
            assert!(
                sized.lines().all(|line| line.starts_with(expected)),
                "{name} with {idle:?} idle CPUs: {sized}"
            );
        }
        // A host dedicated to the gates still sets the bounds outright.
        let both = [
            ("AETHYME_GATE_BUILD_JOBS", "4"),
            ("AETHYME_GATE_TEST_THREADS", "4"),
            ("AETHYME_GATE_IDLE_CPUS", "10"),
        ];
        let dedicated = run(name, &both);
        assert!(
            dedicated.lines().all(|line| line.starts_with("4\t4\t4\t")),
            "{name} let the idle count override the gate settings: {dedicated}"
        );
    }
}

/// The local cargo-test gate runs nextest on the selection the shared
/// `test-like-ci.sh --print-selection` reports, and on the whole workspace
/// whenever that selection is not a filter: the whole workspace was
/// requested, nothing changed, or the selector failed. Doctests and examples
/// always cover the workspace.
#[test]
#[cfg(unix)]
fn cargo_test_runs_the_changed_selection_and_otherwise_the_workspace() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let cargo = bin.join("cargo");
    fs::write(
        &cargo,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$MOCK_EVENTS\"\n",
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
    let scripts = root.join("packages/aethyme/scripts");
    fs::create_dir_all(&scripts).unwrap();
    let selector = scripts.join("test-like-ci.sh");
    fs::write(
        &selector,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"$MOCK_SELECTOR_ARGS\"\nprintf '%s\\n' \"$MOCK_SELECTION\"\nexit \"$MOCK_SELECTOR_STATUS\"\n",
    )
    .unwrap();
    fs::set_permissions(&selector, fs::Permissions::from_mode(0o700)).unwrap();
    let events = root.join("events");
    let selector_args = root.join("selector-args");
    let gates = load_gates(&repo_root()).unwrap();
    let gate = gates.iter().find(|gate| gate.name == "cargo-test").unwrap();
    let run = |selection: &str, status: &str| {
        fs::write(&events, "").unwrap();
        let output = Command::new("/bin/sh")
            .args(["-c", &gate.command])
            .current_dir(root)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("AETHYME_GATE_CACHE_DIR", root.join("cache"))
            .env_remove("AETHYME_GATE_BUILD_JOBS")
            .env_remove("AETHYME_GATE_TEST_THREADS")
            .env_remove("AETHYME_GATE_IDLE_CPUS")
            .env("MOCK_EVENTS", &events)
            .env("MOCK_SELECTOR_ARGS", &selector_args)
            .env("MOCK_SELECTION", selection)
            .env("MOCK_SELECTOR_STATUS", status)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{selection:?}/{status}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let log = fs::read_to_string(&events).unwrap();
        let nextest: Vec<&str> = log
            .lines()
            .filter(|line| line.starts_with("nextest run"))
            .collect();
        assert_eq!(nextest.len(), 1, "{log}");
        assert!(
            log.lines().any(|line| line.contains("--workspace --doc")),
            "{log}"
        );
        assert!(
            log.lines()
                .any(|line| line.contains("--workspace --examples")),
            "{log}"
        );
        nextest[0].to_string()
    };

    let filter = "rdeps(aethyme-graph-schema) | package(aethyme-cli)";
    let selected = run(filter, "0");
    assert!(
        selected.ends_with(&format!("-E {filter}")),
        "the changed selection must reach nextest: {selected}"
    );
    assert!(
        selected.contains("--workspace --profile local"),
        "{selected}"
    );
    // A filter that matches no test is not a failure of the change.
    assert!(selected.contains("--no-tests warn"), "{selected}");
    assert_eq!(
        fs::read_to_string(&selector_args).unwrap(),
        "--base aethyme/integration --print-selection\n"
    );

    for (selection, status) in [
        ("workspace", "0"),
        ("none", "0"),
        ("", "0"),
        ("rdeps(x)", "2"),
    ] {
        let whole = run(selection, status);
        assert!(
            !whole.contains(" -E ") && !whole.contains("--no-tests"),
            "{selection:?}/{status} must run the whole workspace: {whole}"
        );
    }
}

/// Run the shipped shell commands against recording tools. A hostile inherited
/// environment must not undo local resource bounds; no real build runs here.
#[test]
#[cfg(unix)]
fn local_rust_gates_bound_build_and_test_workers() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let cargo = bin.join("cargo");
    fs::write(&cargo, r#"#!/bin/sh
set -eu
printf '%s\t%s\t%s\t%s\n' "$CARGO_BUILD_JOBS" "$RUST_TEST_THREADS" "$NEXTEST_TEST_THREADS" "$*" >> "$MOCK_EVENTS"
if [ "$*" = 'nextest --version' ]; then
  test "$MOCK_NEXTEST" = available
  exit $?
fi
case "$*" in
  *"$MOCK_FAILURE"*) test "$MOCK_FAILURE" = none || exit 73 ;;
esac
"#).unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
    let git = bin.join("git");
    fs::write(
        &git,
        "#!/bin/sh\nprintf '0000000000000000000000000000000000000000\\n'\n",
    )
    .unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
    // fast-guards asks the shipped selector for its tests; this fixture has
    // no checkout, so a stand-in answers with a fixed filterset.
    let selector = root.join("packages/aethyme/scripts/prepush-selection.sh");
    fs::create_dir_all(selector.parent().unwrap()).unwrap();
    fs::write(&selector, "#!/bin/sh\necho 'binary_id(stub)'\n").unwrap();
    fs::set_permissions(&selector, fs::Permissions::from_mode(0o700)).unwrap();
    let events = root.join("events");
    let gates = load_gates(&repo_root()).unwrap();
    let names = [
        "fast-guards",
        "cargo-test",
        "script-contract",
        "workflow-contract",
        "gate-policy",
        "cross-process-contract",
    ];
    for name in names {
        let gate = gates.iter().find(|gate| gate.name == name).unwrap();
        for nextest in ["available", "absent"] {
            // Full-suite failures must propagate even though docs/examples still run.
            let failures: &[&str] = if name == "cargo-test" {
                if nextest == "available" {
                    &["none", "build ", "nextest run", "--doc", "--examples"]
                } else {
                    &["none", "test --locked --workspace --quiet", "--examples"]
                }
            } else {
                &["none"]
            };
            for failure in failures {
                fs::write(&events, "").unwrap();
                let output = Command::new("/bin/sh")
                    .args(["-c", &gate.command])
                    .current_dir(root)
                    .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                    .env("AETHYME_GATE_CACHE_DIR", root.join("cache"))
                    // The main-branch gate job sets these for its own run, and
                    // the broker sets the idle count for every gate.
                    .env_remove("AETHYME_GATE_BUILD_JOBS")
                    .env_remove("AETHYME_GATE_TEST_THREADS")
                    .env_remove("AETHYME_GATE_IDLE_CPUS")
                    .env("CARGO_BUILD_JOBS", "99")
                    .env("RUST_TEST_THREADS", "99")
                    .env("NEXTEST_TEST_THREADS", "99")
                    .env("MOCK_NEXTEST", nextest)
                    .env("MOCK_FAILURE", failure)
                    .env("MOCK_EVENTS", &events)
                    .output()
                    .unwrap();
                assert_eq!(
                    output.status.success(),
                    *failure == "none",
                    "{name}/{nextest}/{failure}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let log = fs::read_to_string(&events).unwrap();
                assert!(!log.is_empty(), "{name} must execute Cargo");
                for line in log.lines() {
                    assert!(
                        line.starts_with("1\t2\t2\t"),
                        "{name} inherited unbounded workers: {line}"
                    );
                }
                if name == "cargo-test" {
                    assert!(log.contains("--examples"));
                    if nextest == "available" {
                        assert!(log.contains("build --locked --workspace --bins"));
                        if *failure == "build " {
                            assert!(!log.contains("nextest run"));
                        } else {
                            assert!(log.contains("nextest run --locked --workspace --profile local --build-jobs 1 --no-fail-fast"));
                        }
                        assert!(log.contains("--doc"));
                    } else {
                        assert!(!log.contains("nextest run"));
                        assert!(!log.contains("build --locked"));
                        assert!(log.contains("test --locked --workspace --quiet --no-fail-fast"));
                    }
                }
            }
        }
    }
}

#[test]
fn contract_check_has_a_separate_managed_cache_from_workspace_tests() {
    let gates = load_gates(&repo_root()).expect("the shipped gates.toml parses");
    let find = |name: &str| {
        gates
            .iter()
            .find(|gate| gate.name == name)
            .unwrap()
            .managed_cache
            .as_ref()
            .unwrap()
    };
    assert_ne!(
        find("cross-process-contract").key,
        find("cargo-test").key,
        "contract checks should not wait for the workspace test cache"
    );
    assert_eq!(
        find("fast-guards").key,
        find("cargo-test").key,
        "workspace test gates must still reuse the same cache"
    );
}

/// A gate waiting for its managed cache must be able to outwait one whole run
/// of any gate that shares the cache.
///
/// Each cache is one exclusive lease, so a waiter is served only once the
/// holder's run ends. The longest a holder runs is its own timeout, scaled up
/// for load when it is load-admitted (`Gate::longest_timeout_seconds`): that is
/// why the bound is computed per gate and compared per cache key, and never as
/// one maximum across caches that do not exclude each other. A waiter served
/// later in a queue may still wait longer; this asserts only that a single
/// healthy holder can no longer make a waiter give up.
#[test]
fn managed_cache_waits_outlast_the_longest_holder_of_their_cache() {
    let gates = load_gates(&repo_root()).expect("the shipped gates.toml parses");
    let cache_key =
        |gate: &aethyme_broker::Gate| gate.managed_cache.as_ref().map(|cache| cache.key.clone());
    let managed: Vec<_> = gates
        .iter()
        .filter(|gate| gate.managed_cache.is_some())
        .collect();
    assert!(!managed.is_empty(), "no gate uses a managed Rust cache");
    for waiter in &managed {
        let (holder, longest) = managed
            .iter()
            .filter(|holder| cache_key(holder) == cache_key(waiter))
            .map(|holder| {
                let longest = holder.longest_timeout_seconds().unwrap_or_else(|| {
                    panic!("{} holds a managed cache with no timeout", holder.name)
                });
                (holder.name.as_str(), longest)
            })
            .max_by_key(|(_, longest)| *longest)
            .expect("a waiter shares its cache with itself");
        assert!(
            waiter.resource_wait_seconds >= longest,
            "{} waits {} s for its cache, but {holder} may hold it for {longest} s",
            waiter.name,
            waiter.resource_wait_seconds,
        );
    }
}

/// A Rust gate compiles, so it must queue with every other build on the host.
///
/// `cost` orders gates and bounds this repository's own scheduler; it reserves
/// nothing on the machine. Until 2026-11-12 a gate therefore compiled beside
/// any number of local cargo runs, which reserve the same pool through
/// `with-host-capacity.sh`. A pool refuses callers that disagree on its limit,
/// so the limit here is read from that script rather than repeated.
#[test]
fn every_rust_gate_draws_its_cost_from_the_host_build_pool() {
    let root = repo_root();
    let script = fs::read_to_string(root.join("packages/aethyme/scripts/with-host-capacity.sh"))
        .expect("the host capacity script is readable");
    let setting = |name: &str| {
        script
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{name}=")))
            .unwrap_or_else(|| panic!("with-host-capacity.sh no longer sets {name}="))
            .to_owned()
    };
    let script_pool = setting("pool");
    let script_limit: u32 = setting("limit").parse().expect("limit is a count");

    let gates = load_gates(&root).expect("the shipped gates.toml parses");
    let rust_gates: Vec<_> = gates
        .iter()
        .filter(|gate| gate.managed_cache.is_some())
        .collect();
    assert!(!rust_gates.is_empty(), "no gate uses a managed Rust cache");
    for gate in rust_gates {
        let draws: Vec<_> = gate
            .resources
            .iter()
            .filter_map(|requirement| match &requirement.resource {
                HostResourceKind::Capacity {
                    pool, units, limit, ..
                } => Some((pool, *units, *limit)),
                _ => None,
            })
            .collect();
        assert_eq!(
            draws.len(),
            1,
            "{} must draw from exactly one capacity pool",
            gate.name
        );
        let (pool, units, limit) = draws[0];
        assert_eq!(pool, &script_pool, "{} draws from another pool", gate.name);
        assert_eq!(limit, script_limit, "{} declares another limit", gate.name);
        assert_eq!(
            i64::from(units),
            gate.cost,
            "{} must draw its cost in units",
            gate.name
        );
    }
}
