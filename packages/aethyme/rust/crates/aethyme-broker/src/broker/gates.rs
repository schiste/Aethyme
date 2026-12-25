use super::*;

mod affected;
mod all_runs;
mod checkout_runs;
mod checkpoint_recovery;
mod definitions;
mod graph_impact;
mod inputs;
mod integrity;
mod named_runs;
mod policy_trust;
mod promoted_conflicts;
mod repair;
mod session_runs;

#[cfg(test)]
#[test]
fn disabled_graph_authority_does_not_hash_gate_checkout() {
    let root = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "fixture",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(root.path())
                .status()
                .unwrap()
                .success()
        );
    }
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root.path()).unwrap();
    let checkout = GitRepo::discover(root.path()).unwrap();

    let recorder = crate::phase_telemetry::Recorder::default();
    let _record = crate::phase_telemetry::install(recorder.clone());
    broker.record_graph_integrity(&checkout, None).unwrap();

    let (_, counts) = recorder.totals();
    assert_eq!(counts.get("gate_graph_integrity_disabled_skip"), Some(&1));
    assert!(!counts.contains_key("graph_integrity_tree_hash"));
}

#[cfg(all(test, unix))]
mod timeout_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Command;
    use std::time::{Duration, Instant};

    const CHILD_MODE: &str = "AETHYME_ISSUE_481_GIT_TIMEOUT_CHILD";
    const REAL_GIT: &str = "AETHYME_ISSUE_481_REAL_GIT";
    const ARM_PATH: &str = "AETHYME_ISSUE_481_ARM_PATH";
    const HIT_PATH: &str = "AETHYME_ISSUE_481_HIT_PATH";
    const SLEEP_SECONDS: &str = "AETHYME_ISSUE_481_SLEEP_SECONDS";
    const TEST_NAME: &str =
        "broker::gates::timeout_tests::affected_gate_selection_refuses_timed_out_git_reads";

    #[test]
    fn affected_gate_selection_refuses_timed_out_git_reads() {
        if let Some(mode) = std::env::var_os(CHILD_MODE) {
            run_child(mode.to_str().expect("UTF-8 test mode"));
            return;
        }

        let real_git = find_real_git();
        let executable = std::env::current_exe().expect("test executable");
        for (mode, git_timeout_seconds, sleep_seconds) in [
            ("swallowed-command-timeout", "1", "2"),
            ("shared-phase-deadline", "10", "7"),
        ] {
            let owner = tempfile::tempdir().expect("fixture owner");
            let shim_dir = owner.path().join("bin");
            std::fs::create_dir(&shim_dir).expect("create Git shim directory");
            let shim = shim_dir.join("git");
            std::fs::write(
                &shim,
                "#!/bin/sh\n\
                 if [ -f \"$AETHYME_ISSUE_481_ARM_PATH\" ] && [ \"$#\" -eq 4 ] &&\n\
                    [ \"$1\" = rev-parse ] && [ \"$2\" = --verify ] &&\n\
                    [ \"$3\" = --quiet ] &&\n\
                    [ \"$4\" = 'refs/heads/aethyme/integration^{commit}' ]; then\n\
                   : > \"$AETHYME_ISSUE_481_HIT_PATH\"\n\
                   exec /bin/sleep \"$AETHYME_ISSUE_481_SLEEP_SECONDS\"\n\
                 fi\n\
                 exec \"$AETHYME_ISSUE_481_REAL_GIT\" \"$@\"\n",
            )
            .expect("write Git shim");
            let mut permissions = std::fs::metadata(&shim)
                .expect("stat Git shim")
                .permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&shim, permissions).expect("make Git shim executable");

            let arm_path = owner.path().join("armed");
            let hit_path = owner.path().join("hit");
            let mut paths = vec![shim_dir.clone()];
            paths.extend(std::env::split_paths(
                &std::env::var_os("PATH").expect("test PATH"),
            ));
            let child_path = std::env::join_paths(paths).expect("join child PATH");

            let mut child = Command::new(&executable);
            child
                .args(["--exact", TEST_NAME, "--nocapture"])
                .env(CHILD_MODE, mode)
                .env(REAL_GIT, &real_git)
                .env(ARM_PATH, &arm_path)
                .env(HIT_PATH, &hit_path)
                .env(SLEEP_SECONDS, sleep_seconds)
                .env("AETHYME_GIT_TIMEOUT_SECS", git_timeout_seconds)
                // The fault is injected into the `git` program; in-process
                // reads would answer before reaching it.
                .env(crate::git_read::IN_PROCESS_ENV, "0")
                .env("PATH", child_path);
            let output = match crate::bounded_output::output_limited(
                &mut child,
                Duration::from_secs(30),
                1024 * 1024,
            )
            .expect("observe isolated timeout child")
            {
                crate::bounded_output::LimitedOutput::Completed(output) => output,
                crate::bounded_output::LimitedOutput::Deadline => {
                    panic!("child mode {mode} exceeded the 30s observation budget")
                }
                crate::bounded_output::LimitedOutput::OutputLimit => {
                    panic!("child mode {mode} exceeded the 1MiB per-stream output limit")
                }
            };
            assert!(
                output.status.success(),
                "child mode {mode} failed:\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            assert!(
                hit_path.is_file(),
                "child mode {mode} did not reach the guarded integration-ref lookup"
            );
        }
    }

    fn run_child(mode: &str) {
        let (expected_git_timeout, maximum_call_elapsed) = match mode {
            "swallowed-command-timeout" => ("1", Duration::from_secs(6)),
            "shared-phase-deadline" => (
                "10",
                Duration::from_millis(GATES_AFFECTED_PHASE_BUDGET_MS + 1_500),
            ),
            _ => panic!("unexpected test mode {mode:?}"),
        };
        assert_eq!(
            std::env::var("AETHYME_GIT_TIMEOUT_SECS").expect("per-command Git timeout"),
            expected_git_timeout,
            "use the per-command timeout selected by the parent"
        );

        let real_git = std::env::var_os(REAL_GIT).expect("real Git path");
        let repository = tempfile::tempdir().expect("repository fixture");
        let repository_root = repository
            .path()
            .canonicalize()
            .expect("canonicalize repository fixture");
        std::fs::create_dir(repository_root.join(".aethyme"))
            .expect("create repository config directory");
        std::fs::write(
            repository_root.join(crate::gates::GATES_CONFIG_RELPATH),
            "[[gate]]\nname = \"fixture\"\ncommand = \"true\"\n",
        )
        .expect("write gate configuration");
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.name", "Timeout Test"],
            vec!["config", "user.email", "timeout@example.invalid"],
            vec!["add", ".aethyme/gates.toml"],
            vec!["commit", "--allow-empty", "-qm", "fixture"],
        ] {
            let output = Command::new(&real_git)
                .args(args)
                .current_dir(&repository_root)
                .output()
                .expect("run fixture Git command");
            assert!(
                output.status.success(),
                "fixture Git command failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        let storage = crate::test_storage::TestStorage::new();
        let gates = crate::gates::load_gates(&repository_root).expect("load fixture gates");
        let policy = crate::broker::gate_trust::GatePolicy::from_parts(&gates, None);
        crate::broker::gate_trust::record_trust_for_host_state(
            &repository_root,
            &storage.host_state_dir(),
            &[policy.policy_sha256.as_str()],
            "fixture",
        )
        .expect("trust the fixture gate policy in fixture-owned host state");
        let mut broker = storage.open(&repository_root).expect("open fixture broker");
        let session = broker
            .start_worktree("timeout fixture", None)
            .expect("start fixture worktree");

        std::fs::write(std::env::var_os(ARM_PATH).expect("arm path"), b"armed\n")
            .expect("arm exact integration-ref shim");
        let call_started = Instant::now();
        let result = broker.affected_gates_with_timings(session.id);
        let call_elapsed = call_started.elapsed();
        assert!(
            call_elapsed <= maximum_call_elapsed,
            "mode {mode} exceeded the affected-gate call bound {maximum_call_elapsed:?}: {call_elapsed:?}"
        );
        match result {
            Err(BrokerOpError::Git(GitError::TimedOut { args, .. })) => {
                assert_eq!(args, "gates affected input selection");
            }
            other => panic!(
                "timed-out gate input selection must return a typed Git timeout, got {other:?}"
            ),
        }
    }

    fn find_real_git() -> std::path::PathBuf {
        std::env::split_paths(&std::env::var_os("PATH").expect("test PATH"))
            .map(|directory| directory.join("git"))
            .find(|candidate| candidate.is_file())
            .expect("find real Git executable on the parent PATH")
    }
}
