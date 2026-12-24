//! Native `aethyme repo` UX subcommands (python-retirement Phase 3 flip).
//!
//! Handles the deployment/onboarding/telemetry/hygiene slice of the repo
//! group: `deploy-skills`, `compile-skills`,
//! `init-onboarding-overrides`, `validate-onboarding-overrides`,
//! `init-agents-overrides`, `validate-agents-overrides`,
//! `record-wrapper-invocation` (hidden), `experience-telemetry`,
//! `experience-status`, `commit-message-template`,
//! `lint-commit-message`. The engine-facing basics (`ingest`, `inspect`,
//! `warm`, `engine-info`) stay in
//! `aethyme_engine::repo_cli`; anything else returns
//! [`Outcome::Delegate`] so the router can produce its unified
//! unknown-subcommand error.
//!
//! Stdout is byte-compatible with the deleted Click commands
//! (`src/cli.py` repo group before the Phase 3 flip). Error surfaces
//! follow the Phase 2 precedent: Click's `Error: {message}` line without
//! the usage block, exit 2 for usage errors, exit 1 for
//! ClickException-style runtime errors.
//!
//! Fire-and-forget hardening (plan Phase 3 risk): the hidden
//! `record-wrapper-invocation` hook command logs argument-parse failures
//! into the repo-local telemetry ledger (event type
//! `wrapper.invocation-error`) when a usable repo directory is
//! identifiable, instead of dying silently behind the hook's `|| true`.

use crate::pyjson::{self, py_bool, Value};
use crate::{agents, hygiene, onboarding, skills, telemetry, AGENTS_OVERRIDE_PATH};
use std::path::{Path, PathBuf};

mod args;
mod commit_message;
mod context;
mod experience;
mod init;
mod skill_commands;
mod status;
mod validate;
mod wrapper;

use args::parse_args;
use commit_message::run_commit_message_template;
use commit_message::run_lint_commit_message;
use context::append_event_or_error;
use context::py_path_str;
use context::require_repo_dir;
use experience::join_str_list;
use experience::run_experience_telemetry;
use init::run_init_agents_overrides;
use init::run_init_onboarding_overrides;
#[cfg(test)]
use init::write_override;
use skill_commands::run_compile_skills;
use skill_commands::run_deploy_skills;
use status::run_experience_status;
use status::run_hook_envelope;
use validate::run_validate_agents_overrides;
use validate::run_validate_onboarding_overrides;
use wrapper::run_record_wrapper_invocation;

/// Result of dispatching a repo subcommand.
pub enum Outcome {
    /// Command ran natively; carries the process exit code.
    Handled(u8),
    /// Not one of the Phase 3 subcommands.
    Delegate,
}

/// Run `repo <subcommand> ...` with `args` excluding the leading `repo`.
/// Embedded templates and PATH-based commands keep every subcommand usable
/// without an Aethyme source checkout.
pub fn run(args: &[String]) -> Outcome {
    let Some(subcommand) = args.first() else {
        return Outcome::Delegate;
    };
    let rest = &args[1..];
    let code = match subcommand.as_str() {
        "deploy-skills" => run_deploy_skills(rest),
        "compile-skills" => run_compile_skills(rest),
        "init-onboarding-overrides" => run_init_onboarding_overrides(rest),
        "validate-onboarding-overrides" => run_validate_onboarding_overrides(rest),
        "init-agents-overrides" => run_init_agents_overrides(rest),
        "validate-agents-overrides" => run_validate_agents_overrides(rest),
        "record-wrapper-invocation" => run_record_wrapper_invocation(rest),
        "hook-envelope" => run_hook_envelope(rest),
        "experience-telemetry" => run_experience_telemetry(rest),
        "experience-status" => run_experience_status(rest),
        "commit-message-template" => run_commit_message_template(rest),
        "lint-commit-message" => run_lint_commit_message(rest),
        _ => return Outcome::Delegate,
    };
    Outcome::Handled(code)
}

// ── argument helpers ────────────────────────────────────────────────────────

fn usage_error(message: &str) -> u8 {
    eprintln!("Error: {message}");
    2
}

fn runtime_error(message: &str) -> u8 {
    eprintln!("Error: {message}");
    1
}

struct ParsedArgs {
    positionals: Vec<String>,
    flags: Vec<String>,
    options: Vec<(String, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_initializers_have_a_single_writer_until_forced() {
        use std::{
            fs, thread,
            time::{SystemTime, UNIX_EPOCH},
        };
        let dir = std::env::temp_dir().join(format!(
            "override-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("agents.json");
        let barrier = std::sync::Barrier::new(10);
        let winners = thread::scope(|scope| {
            let handles: Vec<_> = (0..10)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        match write_override(&path, "original", false) {
                            Ok(()) => 1,
                            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => 0,
                            Err(e) => panic!("unexpected write error: {e}"),
                        }
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .sum::<usize>()
        });
        assert_eq!(winners, 1);
        assert!(write_override(&path, "ignored", false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        write_override(&path, "replacement", true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "replacement");
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn py_path_str_matches_pathlib_normalization() {
        assert_eq!(py_path_str("/tmp//demo/"), "/tmp/demo");
        assert_eq!(py_path_str("./x"), "x");
        assert_eq!(py_path_str("a/./b"), "a/b");
        assert_eq!(py_path_str("."), ".");
        assert_eq!(py_path_str("/"), "/");
        assert_eq!(py_path_str("x"), "x");
    }

    #[test]
    fn parse_args_handles_inline_values_and_unknown_options() {
        let args: Vec<String> = ["--wrapper=hook", "repo", "--detail", "k=v"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let parsed = parse_args(&args, &[], &["--wrapper", "--detail"]).unwrap();
        assert_eq!(parsed.positionals, vec!["repo"]);
        assert_eq!(parsed.last_option("--wrapper"), Some("hook"));
        assert_eq!(parsed.option_values("--detail"), vec!["k=v"]);

        let bad: Vec<String> = vec!["--nope".to_string()];
        assert!(parse_args(&bad, &[], &[]).is_err());
    }
}
