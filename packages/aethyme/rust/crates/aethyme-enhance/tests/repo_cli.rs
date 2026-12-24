//! The `aethyme repo` subcommands this crate owns: exit codes, output and the
//! files they leave.

mod support;

use aethyme_enhance::repo_cli::{run as dispatch, Outcome};
use support::{run, Run, Scratch};

#[test]
fn child_process() {
    if let Some(args) = support::child_args() {
        match dispatch(&args) {
            Outcome::Handled(code) => std::process::exit(i32::from(code)),
            Outcome::Delegate => std::process::exit(99),
        }
    }
}

fn ok(args: &[&str]) -> Run {
    let result = run(args, "");
    assert_eq!(
        result.code, 0,
        "{args:?}: {}{}",
        result.stdout, result.stderr
    );
    result
}

fn fails(args: &[&str], code: i32, message: &str) {
    let result = run(args, "");
    assert_eq!(
        result.code, code,
        "{args:?}: {}{}",
        result.stdout, result.stderr
    );
    assert!(
        result.stderr.contains(message),
        "{args:?}: {}",
        result.stderr
    );
}

#[test]
fn other_subcommands_are_delegated() {
    assert!(matches!(dispatch(&[]), Outcome::Delegate));
    assert!(matches!(
        dispatch(&["ingest".to_string()]),
        Outcome::Delegate
    ));
}

#[test]
fn every_command_refuses_bad_arguments() {
    let repo = Scratch::new("bad");
    repo.write("file", "x");
    let file = repo.path().join("file");
    let file = file.to_str().unwrap();
    for command in [
        "deploy-skills",
        "compile-skills",
        "init-onboarding-overrides",
        "init-agents-overrides",
        "validate-onboarding-overrides",
        "validate-agents-overrides",
        "record-wrapper-invocation",
        "experience-telemetry",
        "experience-status",
    ] {
        fails(&[command, "--nope"], 2, "No such option: --nope");
        fails(&[command], 2, "Missing argument 'REPO_PATH'.");
        fails(
            &[command, "/no/such/dir"],
            2,
            "Directory '/no/such/dir' does not exist.",
        );
        fails(&[command, file], 2, "is a file.");
    }
    for command in ["hook-envelope", "commit-message-template"] {
        fails(&[command, "--nope"], 2, "No such option: --nope");
        fails(
            &[command, "extra"],
            2,
            "Got unexpected extra argument (extra)",
        );
    }
    fails(
        &["lint-commit-message", "--nope"],
        2,
        "No such option: --nope",
    );
    fails(
        &["deploy-skills", "--force=1", "."],
        2,
        "does not take a value",
    );
    fails(
        &["compile-skills", ".", "--skill"],
        2,
        "requires an argument",
    );
    fails(
        &["compile-skills", repo.arg(), "--skill=other"],
        2,
        "'other' is not one of 'repo-onboarding'",
    );
}

#[test]
fn skills_are_deployed_once_and_removed() {
    let repo = Scratch::new("skills");
    let first = ok(&["deploy-skills", repo.arg()]);
    assert!(first.stdout.contains("Deployed skills: aethyme"));
    assert!(first.stdout.contains("compatibility path"));
    assert!(repo.path().join(".codex/skills/aethyme/SKILL.md").is_file());

    let again = ok(&["deploy-skills", repo.arg()]);
    assert!(again.stdout.contains("All skills already present"));

    let removed = ok(&["deploy-skills", "--remove", repo.arg()]);
    assert!(removed.stdout.contains("Removed skills: aethyme"));
    assert!(!repo.path().join(".codex/skills/aethyme").exists());
    let nothing = ok(&["deploy-skills", "--remove", repo.arg()]);
    assert!(nothing.stdout.contains("No Aethyme skills found"));
}

#[test]
fn a_skills_directory_that_cannot_be_made_is_a_runtime_error() {
    let repo = Scratch::new("blocked-skills");
    repo.write(".codex", "a file");
    fails(&["deploy-skills", repo.arg()], 1, ".codex");
}

#[test]
fn compiling_skills_writes_the_files_and_records_them() {
    let repo = Scratch::new("compile");
    let result = ok(&["compile-skills", repo.arg(), "--skill", "repo-onboarding"]);
    assert!(result
        .stdout
        .contains("  compiled   .aethyme/generated/onboarding.json"));
    assert!(result.stdout.contains("Compiled repo skills for: "));
    assert!(repo
        .path()
        .join(".aethyme/generated/onboarding.json")
        .is_file());
    let log = repo.read(".aethyme/generated/experience-telemetry.jsonl");
    assert!(log.contains("repo.compile-skills"), "{log}");
}

#[test]
fn a_compiled_file_that_cannot_be_written_is_a_runtime_error() {
    let repo = Scratch::new("compile-blocked");
    repo.write(".claude", "a file");
    fails(&["compile-skills", repo.arg()], 1, ".claude");
}

#[test]
fn override_files_are_created_once_and_validated() {
    for (init, validate, path) in [
        (
            "init-onboarding-overrides",
            "validate-onboarding-overrides",
            ".aethyme/overrides/onboarding.json",
        ),
        (
            "init-agents-overrides",
            "validate-agents-overrides",
            ".aethyme/overrides/agents.json",
        ),
    ] {
        let repo = Scratch::new("overrides");
        let absent = ok(&[validate, repo.arg()]);
        assert!(absent.stdout.contains("No override file present: "));

        assert!(ok(&[init, repo.arg()])
            .stdout
            .contains(&format!("Wrote {path}")));
        assert!(ok(&[validate, repo.arg()])
            .stdout
            .contains("Valid override file: "));

        repo.write(path, "mine");
        fails(
            &[init, repo.arg()],
            1,
            "already exists. Use --force to overwrite.",
        );
        assert_eq!(repo.read(path), "mine");
        fails(&[validate, repo.arg()], 1, "Invalid override file: ");

        ok(&[init, "--force", repo.arg()]);
        assert_ne!(repo.read(path), "mine");
    }
}

#[test]
fn an_override_directory_that_cannot_be_made_is_a_runtime_error() {
    let repo = Scratch::new("override-blocked");
    repo.write(".aethyme/overrides", "a file");
    fails(
        &["init-agents-overrides", repo.arg()],
        1,
        ".aethyme/overrides",
    );
}

#[test]
fn an_override_path_that_is_a_directory_cannot_be_overwritten() {
    let repo = Scratch::new("override-dir");
    repo.write(".aethyme/overrides/agents.json/inside", "x");
    fails(
        &["init-agents-overrides", "--force", repo.arg()],
        1,
        "agents.json",
    );
}

fn log(repo: &Scratch) -> String {
    repo.read(".aethyme/generated/experience-telemetry.jsonl")
}

#[test]
fn a_wrapper_invocation_is_recorded_with_its_details() {
    let repo = Scratch::new("wrapper");
    ok(&[
        "record-wrapper-invocation",
        repo.arg(),
        "--wrapper",
        "explore",
        "--detail",
        "mode=brief",
        "--detail=ignored",
    ]);
    let log = log(&repo);
    assert!(log.contains("explore") && log.contains("brief"), "{log}");
    assert!(!log.contains("ignored"), "{log}");
}

#[test]
fn a_wrapper_invocation_that_fails_to_parse_leaves_a_note() {
    let repo = Scratch::new("wrapper-note");
    fails(
        &["record-wrapper-invocation", repo.arg(), "--nope"],
        2,
        "--nope",
    );
    fails(
        &["record-wrapper-invocation", repo.arg()],
        2,
        "Missing option '--wrapper'.",
    );
    let log = log(&repo);
    assert_eq!(log.matches("wrapper.invocation-error").count(), 2, "{log}");
}

#[test]
fn an_unwritable_event_log_is_a_runtime_error() {
    let repo = Scratch::new("log-blocked");
    repo.write(".aethyme/generated/experience-telemetry.jsonl/x", "");
    fails(
        &["record-wrapper-invocation", repo.arg(), "--wrapper", "x"],
        1,
        "experience-telemetry",
    );
    fails(
        &["validate-agents-overrides", repo.arg()],
        1,
        "experience-telemetry.jsonl",
    );
    fails(
        &["init-agents-overrides", repo.arg()],
        1,
        "experience-telemetry.jsonl",
    );
}

#[test]
fn experience_telemetry_reports_an_empty_and_a_used_repository() {
    let repo = Scratch::new("telemetry");
    let empty = ok(&["experience-telemetry", repo.arg()]);
    for line in ["Exists: no", "Events: 0", "Last event: none"] {
        assert!(empty.stdout.contains(line), "{line}: {}", empty.stdout);
    }

    ok(&["compile-skills", repo.arg()]);
    ok(&["init-onboarding-overrides", repo.arg()]);
    ok(&[
        "record-wrapper-invocation",
        repo.arg(),
        "--wrapper",
        "explore",
    ]);
    let used = run(&["experience-telemetry", repo.arg()], "");
    assert_eq!(used.code, 0, "{}", used.stderr);
    for line in [
        "Exists: yes",
        "Events: 3",
        "By type:\n- repo.compile-skills: 1",
        "Wrapper invocations:\n- explore: 1",
        "KPIs:\n- wrapper_total: 1",
        "- stale_targets: ",
        "Signals:\n- ",
        "Override freshness:\n- regeneration_required: ",
        "Recent events:\n- ",
    ] {
        assert!(used.stdout.contains(line), "{line}: {}", used.stdout);
    }

    let json = ok(&["experience-telemetry", "--json-output", repo.arg()]);
    assert!(
        json.stdout.contains("\"event_count\": 3"),
        "{}",
        json.stdout
    );
}

#[test]
fn experience_telemetry_check_fails_on_an_attention_signal() {
    let repo = Scratch::new("attention");
    ok(&["compile-skills", repo.arg()]);
    // An override written after generation makes the artifacts stale.
    repo.write(".aethyme/overrides/onboarding.json", "{}\n");
    for args in [
        &["experience-telemetry", "--check", repo.arg()][..],
        &[
            "experience-telemetry",
            "--check",
            "--json-output",
            repo.arg(),
        ][..],
    ] {
        let result = run(args, "");
        assert_eq!(result.code, 1, "{args:?}: {}", result.stdout);
        assert!(result.stdout.contains("attention"), "{}", result.stdout);
    }
}

#[test]
fn experience_status_writes_the_status_artifacts() {
    let repo = Scratch::new("status");
    let text = ok(&["experience-status", repo.arg()]);
    for line in [
        "Experience status:",
        "  Enhancement: installed=False, verified=False",
        "  Artifacts: onboarding=False",
        "  Recommended next action: ",
        "  Reason: ",
    ] {
        assert!(text.stdout.contains(line), "{line}: {}", text.stdout);
    }
    assert!(repo
        .path()
        .join(".aethyme/generated/experience-status.json")
        .is_file());
    let json = ok(&["experience-status", "--json-output", repo.arg()]);
    assert!(json.stdout.contains("\"recommended_next_action\""));
}

#[test]
fn a_status_that_cannot_be_written_is_a_runtime_error() {
    let repo = Scratch::new("status-blocked");
    repo.write(".aethyme/generated", "a file");
    fails(&["experience-status", repo.arg()], 1, "generated");
}

#[test]
fn the_hook_envelope_wraps_standard_input() {
    let result = run(&["hook-envelope"], "line \"one\"\n");
    assert_eq!(result.code, 0);
    assert!(
        result.stdout.contains(
            r#"{"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": "line \"one\"\n"}}"#
        ),
        "{}",
        result.stdout
    );
    let other = run(&["hook-envelope", "--event", "Stop"], "x");
    assert!(other.stdout.contains("\"hookEventName\": \"Stop\""));
    let empty = run(&["hook-envelope"], "");
    assert_eq!(empty.code, 0);
    assert!(!empty.stdout.contains("hookSpecificOutput"));
}

#[test]
fn the_commit_template_follows_the_type_and_scope() {
    let result = ok(&[
        "commit-message-template",
        "--type",
        "feat",
        "--scope",
        "cli",
    ]);
    assert!(result.stdout.contains("feat(cli): "), "{}", result.stdout);
    let default = ok(&["commit-message-template"]);
    assert!(
        default.stdout.contains("fix(scope): "),
        "{}",
        default.stdout
    );
    fails(
        &["commit-message-template", "--type", "zzz"],
        2,
        "'zzz' is not one of 'fix'",
    );
}

#[test]
fn lint_reads_a_file_a_flag_or_standard_input() {
    let repo = Scratch::new("lint");
    let body = "fix(cli): keep the flag\n\nProblem:\nIt was lost.\n\nDecision:\nKeep it.\n\n\
                Rationale:\nUsers pass it.\n\nValidation:\nA test.\n";
    repo.write("message", body);
    let path = repo.path().join("message");
    let path = path.to_str().unwrap();

    let file = ok(&["lint-commit-message", path]);
    for line in [
        "Valid: yes",
        "Type: fix",
        "Scope: cli",
        "Summary: keep the flag",
        "Body required: yes",
        "Sections: Problem, Decision, Rationale, Validation",
        "Memory candidates:\n- ",
    ] {
        assert!(file.stdout.contains(line), "{line}: {}", file.stdout);
    }

    let inline = ok(&["lint-commit-message", "--message", "docs: say it"]);
    for line in ["Scope: none", "Body required: no", "Sections: none"] {
        assert!(inline.stdout.contains(line), "{line}: {}", inline.stdout);
    }

    let piped = run(&["lint-commit-message"], "nonsense");
    assert_eq!(piped.code, 1);
    assert!(piped.stdout.contains("Valid: no"), "{}", piped.stdout);
    assert!(piped.stdout.contains("Errors:\n- "), "{}", piped.stdout);

    let json = run(
        &[
            "lint-commit-message",
            "--json-output",
            "--message",
            "nonsense",
        ],
        "",
    );
    assert_eq!(json.code, 1);
    assert!(json.stdout.contains("\"ok\": false"), "{}", json.stdout);
    ok(&[
        "lint-commit-message",
        "--json-output",
        "--message",
        "docs: say it",
    ]);
}

#[test]
fn lint_refuses_a_message_it_cannot_take() {
    let repo = Scratch::new("lint-bad");
    fails(
        &["lint-commit-message", "/no/such/file"],
        2,
        "does not exist.",
    );
    fails(&["lint-commit-message", repo.arg()], 2, "is a directory.");
    repo.write("message", "docs: x");
    let path = repo.path().join("message");
    let path = path.to_str().unwrap();
    fails(
        &["lint-commit-message", path, "--message", "y"],
        1,
        "not both",
    );
    std::fs::write(path, [0xff_u8]).unwrap();
    fails(&["lint-commit-message", path], 1, path);
}
