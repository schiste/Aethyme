// Aethyme — top-level CLI binary. Entry point for agents using the
// `aethyme` command.
//
// Single-entrypoint design (issue #31, 2026-07-14):
//   1. `explore` runs **in-process** via the engine library (shared front
//      end in `aethyme_engine::explore_cli`). When the engine daemon isn't
//      running for the target repo, the router starts one (detached, via
//      the sibling `aethyme-engine-cli` serve binary), waits for the
//      socket, and retries — `aethyme explore` just works.
//   2. Everything else is native too: `broker`/`certify`/`init`
//      (aethyme-broker), `deploy`/`repo` UX (aethyme-enhance),
//      `ai-ready`/`autofix` (aethyme-quality), and the engine groups.
//      There is no delegation path: unknown subcommands are errors.
//
// The python-retirement finished here (Phase 6, 2026-08-01). The router
// once shelled out to `python -m src.cli` for unflipped command groups
// and had to *find* that package; `src/` is deleted, so both the
// delegation and the package-finding are gone.
//
// The repo path for explore is found by:
//   1. `--repo <path>` flag (explicit)
//   2. `$AETHYME_REPO` env var
//   3. current directory

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod branches_audit;
mod content_gate_runner;
mod graph_refresh;
mod graph_related;
mod help;
mod readiness_remediation;
mod repository_deploy;
mod repository_enrollment;
mod repository_upgrade;
mod terminal_preview;

#[path = "main_unix/command_classification.rs"]
mod command_classification;
#[path = "main_unix/command_outcomes.rs"]
mod command_outcomes;
#[path = "main_unix/engine_views.rs"]
mod engine_views;
#[path = "main_unix/graph_impact.rs"]
mod graph_impact;
#[path = "main_unix/spelling.rs"]
mod spelling;
#[path = "main_unix/top_level_help.rs"]
mod top_level_help;
use command_classification::eligible_pinned_session_contract;
use command_outcomes::{cli_result_code, measured_engine_command, unknown_subcommand};
use engine_views::{run_explore, run_explore_summary, run_verify_targets};
use graph_impact::run_graph_impact;
use spelling::{resolve_spelling, self_update_args};
use top_level_help::{answer_help, print_top_level_help};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParsedCommand<'a> {
    name: &'a str,
    args: &'a [String],
    compatibility_capability: Option<repository_upgrade::CommandCapability>,
    invocation_surface: Option<repository_upgrade::InvocationSurface>,
}

fn main() -> ExitCode {
    // First, because sockets, pins and handshakes are named for the build.
    aethyme_engine::build_identity::install(
        env!("AETHYME_GIT_REVISION"),
        env!("AETHYME_GIT_COMMIT"),
    );
    // Launcher interception: an `npx`/`npm`/... shim is a symlink to this
    // binary. Decided from argv[0] before anything else is initialised;
    // invoked as `aethyme` this returns at once.
    if let Some(code) = aethyme_broker::mcp::intercept::shim_main() {
        return ExitCode::from(code);
    }
    let args: Vec<String> = env::args().skip(1).collect();
    // Registers a function only: nothing is read until a knowledge gate asks.
    aethyme_broker::knowledge_switch::install();
    // The MCP hub masks its termination signals before any thread exists,
    // so only its signal thread ever receives them.
    if args.len() >= 3
        && args[0] == "mcp"
        && args[1] == "hub"
        && args[2] == "serve"
        && let Err(error) = aethyme_broker::mcp::hub::block_signals_for_hub_process()
    {
        eprintln!("aethyme mcp hub: {error}");
        return ExitCode::from(6);
    }
    aethyme_broker::cli::with_status_read_context(&args, || main_with_args(&args))
}

fn main_with_args(args: &[String]) -> ExitCode {
    let args = args.to_vec();
    if let Some(code) = aethyme_broker::agent_supervisor::dispatch(&args) {
        return ExitCode::from(code);
    }
    if args.is_empty() {
        print_top_level_help(false);
        return ExitCode::from(2);
    }
    // Help is answered before the compatibility preflight and before any
    // command runs, so asking what a command does has no side effects.
    if matches!(args[0].as_str(), "-h" | "--help") {
        print_top_level_help(true);
        return ExitCode::SUCCESS;
    }
    if help::wants_help(&args)
        && let Some(route) = help::route(&args)
    {
        return answer_help(route, &args);
    }
    let invocation_args = args.clone();
    let args = match resolve_spelling(args) {
        Ok(args) => args,
        Err(code) => return code,
    };
    let Some(command) = ParsedCommand::parse(&args) else {
        print_top_level_help(false);
        return ExitCode::from(2);
    };

    let mut broker_compatibility_mode = aethyme_broker::cli::CompatibilityMode::Normal;
    if let Some(capability) = command.compatibility_capability
        && let Ok(cwd) = env::current_dir()
    {
        let surface = command
            .invocation_surface
            .unwrap_or(repository_upgrade::InvocationSurface::BrokerCommand);
        let initial = repository_upgrade::compatibility_decision(
            &cwd,
            capability,
            repository_upgrade::CompatibilityContext {
                surface,
                ..repository_upgrade::CompatibilityContext::default()
            },
        );
        let pinned_contract = initial
            .as_ref()
            .filter(|decision| {
                matches!(
                    capability,
                    repository_upgrade::CommandCapability::SessionContinuation
                        | repository_upgrade::CommandCapability::ManagedPreCommit
                ) && matches!(
                    decision.repository,
                    repository_upgrade::RepositoryCompatibility::UpgradeRequired
                        | repository_upgrade::RepositoryCompatibility::UpgradeInProgress
                )
            })
            .and_then(|_| eligible_pinned_session_contract(&cwd, command.args));
        let decision = if pinned_contract.is_some() {
            repository_upgrade::compatibility_decision(
                &cwd,
                capability,
                repository_upgrade::CompatibilityContext {
                    session_contract: pinned_contract.as_ref(),
                    surface,
                },
            )
        } else {
            initial
        };
        if let Some(decision) = decision {
            if let Some(message) = decision.refusal_message() {
                if let Some(hook_message) = decision.managed_pre_commit_refusal_message() {
                    if aethyme_broker::cli::json_requested(&invocation_args) {
                        let code = aethyme_broker::cli::report_dispatch_error(
                            &invocation_args,
                            1,
                            &hook_message,
                        );
                        return ExitCode::from(code);
                    }
                    eprintln!("{hook_message}");
                    return ExitCode::from(1);
                }
                let code =
                    aethyme_broker::cli::report_dispatch_error(&invocation_args, 1, &message);
                return ExitCode::from(code);
            }
            if decision.execution == repository_upgrade::CompatibilityExecution::ReadOnlySnapshot {
                broker_compatibility_mode =
                    aethyme_broker::cli::CompatibilityMode::ReadOnlySnapshot(
                        decision.read_only_compatibility(),
                    );
            }
        }
    }

    match command.name {
        "-V" | "--version" => {
            print_version();
            ExitCode::SUCCESS
        }
        "knowledge" => {
            // The repository switch, the metrics log and the reader each ask
            // which checkout this is. No knowledge command removes a checkout
            // or closes a session, so its own files may answer, as in a hook.
            aethyme_broker::CHECKOUT_IDENTITY_FROM_FILES
                .store(true, std::sync::atomic::Ordering::Relaxed);
            // Below the root Git still answers: once per process, except in
            // the server, which outlives the state it would remember.
            if args.get(1).map(String::as_str) != Some("mcp") {
                aethyme_broker::enable_repository_identity_memory();
            }
            ExitCode::from(aethyme_broker::cli::run_knowledge(&args[1..]))
        }
        "explore" => measured_engine_command(&args, || run_explore(&args[1..])),
        "verify-targets" => run_verify_targets(&args[1..]),
        // Reader sibling of verify-targets over the SAME saved
        // answer-json (python-retirement Phase 5.5): the compact
        // decision surface deployed skills used to build with a
        // `.venv/bin/python` heredoc.
        "explore-summary" => run_explore_summary(&args[1..]),
        // Native since python-retirement Phase 1 (the Python `query`
        // group is deleted). Errors keep Click's `Error: {msg}` shape
        // and exit 1 so scripted consumers see the same surface.
        "graph" if args.get(1).map(String::as_str) == Some("impact") => {
            measured_engine_command(&args, || run_graph_impact(&args[2..]))
        }
        "graph" if args.get(1).map(String::as_str) == Some("related") => {
            measured_engine_command(&args, || graph_related::run(&args[2..]))
        }
        "graph" if graph_refresh::handles(&args[1..]) => {
            measured_engine_command(&args, || graph_refresh::run(&args[1..]))
        }
        "graph" => measured_engine_command(&args, || {
            cli_result_code(aethyme_engine::graph_cli::run(&args[1..]))
        }),
        "analyze" => measured_engine_command(&args, || {
            cli_result_code(aethyme_engine::analyze_cli::run(&args[1..]))
        }),
        "facts" => measured_engine_command(&args, || {
            cli_result_code(aethyme_engine::facts_cli::run_facts(&args[1..]))
        }),
        "intents" => match aethyme_engine::facts_cli::run_intents(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("Error: {message}");
                ExitCode::from(1)
            }
        },
        // Fully native since python-retirement Phase 3: the engine-facing
        // basics answer in aethyme_engine::repo_cli, the UX subcommands
        // (skills, overrides, telemetry, commit hygiene) in
        // aethyme_enhance::repo_cli. The Python repo group is deleted;
        // unknown subcommands (and `--help`) get the native error shape
        // like the other native groups.
        // `repo branches audit` is native to the router: it needs neither
        // the engine nor the enhance templates.
        "content-gate" => ExitCode::from(content_gate_runner::run(&args[1..])),
        "repo" if args.get(1).map(String::as_str) == Some("branches") => {
            ExitCode::from(branches_audit::run(&args[2..]))
        }
        "repo" => match aethyme_engine::repo_cli::run(&args[1..]) {
            aethyme_engine::repo_cli::Outcome::Handled(Ok(())) => ExitCode::SUCCESS,
            aethyme_engine::repo_cli::Outcome::Handled(Err(message)) => {
                eprintln!("Error: {message}");
                ExitCode::from(1)
            }
            aethyme_engine::repo_cli::Outcome::Delegate => {
                match aethyme_enhance::repo_cli::run(&args[1..]) {
                    aethyme_enhance::repo_cli::Outcome::Handled(code) => ExitCode::from(code),
                    aethyme_enhance::repo_cli::Outcome::Delegate => {
                        eprintln!(
                            "Error: unsupported repo subcommand: {}",
                            args.get(1).map(String::as_str).unwrap_or("<none>")
                        );
                        ExitCode::from(2)
                    }
                }
            }
        },
        "task" => measured_engine_command(&args, || {
            cli_result_code(aethyme_engine::task_cli::run(&args[1..]))
        }),
        "query" => measured_engine_command(&args, || {
            cli_result_code(aethyme_engine::query_cli::run(&args[1..]))
        }),
        // The agent-surface hook entry point the Aethyme plugin shims
        // to. One stable spelling so an installed plugin never has to
        // match an installed CLI version.
        "hook" => {
            // A hook owns this process. Those that close nothing answer
            // checkout identity from files; the others ask Git once per
            // checkout (a session start asked the same questions 30 times).
            // Branch, policy, lease and session checks run on every call.
            let event = args.get(1).map(String::as_str);
            if matches!(event, Some("UserPromptSubmit" | "PreToolUse" | "Stop")) {
                aethyme_broker::CHECKOUT_IDENTITY_FROM_FILES
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            if event != Some("UserPromptSubmit") {
                aethyme_broker::enable_repository_identity_memory();
            }
            let running_build_banner = build_banner();
            ExitCode::from(aethyme_broker::agent_hook::run_with_build_banner(
                &args[1..],
                &running_build_banner,
            ))
        }
        // The other half of that stability: the binary that answers
        // `hook` is the one that registers the hooks, so a plugin
        // installed this way cannot be paired with a CLI too old to
        // serve it.
        "plugin" => ExitCode::from(aethyme_broker::plugin_cli::run(&args[1..])),
        // Opt-in Local collaboration (#680). Disabled unless the repository's
        // [collaboration] policy enables it; nothing runs in the background.
        "collab" => ExitCode::from(aethyme_broker::collaboration_cli::run(&args[1..])),
        // Declared runnable environments per worktree (#1208). Profiles,
        // validation and plans are read-only (#1209).
        "env" => ExitCode::from(aethyme_broker::environments::cli::run(&args[1..])),
        // Opt-in MCP server launching: offline launcher resolution and an
        // exec'ing connect (no extra process). Writes no agent configuration.
        "mcp" => ExitCode::from(aethyme_broker::mcp::cli::run(&args[1..])),
        // What Aethyme stores on this host, its budgets and the worker
        // that keeps it within them.
        "storage" => ExitCode::from(aethyme_broker::storage_ledger::cli::run(&args[1..])),
        // Archiving of closed agent transcripts: on by default, off when the
        // host's settings say `archive = false`.
        "transcripts" => ExitCode::from(aethyme_broker::transcripts::cli::run(&args[1..])),
        // Broker commands have been native Rust from birth (issue #31).
        "broker" if readiness_remediation::is_command(command.args) => {
            ExitCode::from(readiness_remediation::run(&command.args[1..]))
        }
        "broker" => {
            aethyme_broker::enable_repository_identity_memory();
            ExitCode::from(aethyme_broker::cli::run_resolved_with_mode(
                command.args,
                broker_compatibility_mode,
            ))
        }
        "update" => ExitCode::from(aethyme_broker::run_update_cli(command.args)),
        // #293/#251: the supported upgrade path, spelled as the decision named it.
        "self-update" => ExitCode::from(aethyme_broker::run_update_cli(&self_update_args(
            command.args,
        ))),
        "upgrade" => ExitCode::from(repository_upgrade::run(command.args)),
        // Certification — top-level by design (the "airport certification"
        // inspection). Strictly read-only; adaptive setup lives in
        // `broker scaffold`.
        "certify" => ExitCode::from(aethyme_broker::cli::run_resolved(&args)),
        // Guided setup — certify + scaffold + gates draft in sequence,
        // idempotent. Top-level like certify: it is the first command a
        // new repo runs.
        "init" => ExitCode::from(aethyme_broker::cli::run_resolved(&args)),
        "deploy" => ExitCode::from(repository_deploy::run(&args[1..])),
        // Repository enrollment lives under deploy. Its --generated-only
        // mode exposes the embedded discoverability renderer without broker
        // scaffolding; unknown forms remain native errors.
        // Native since python-retirement Phase 4 (the Python `ai-ready`
        // command and src/scorecard/ are deleted). The 8 detectors,
        // integer scoring, and json/md renderers live in the
        // aethyme-quality crate; stdout and report bytes are parity-
        // verified against the last Python implementation. Usage errors
        // keep Click's `Error: {message}` line without the usage block
        // (Phase 2 precedent).
        "ai-ready" => ExitCode::from(aethyme_quality::ai_ready_cli::run(&args[1..])),
        "quality" => ExitCode::from(aethyme_quality::quality_cli::run(&args[1..])),
        // Native since python-retirement Phase 5 (the Python `autofix`
        // command and src/autofixers/ are deleted). The safety/risk
        // engine, patch generation, the 5 fixers, and the git/PR helper
        // live in the same aethyme-quality crate; stdout, produced
        // unified diffs, and post-apply trees are parity-verified
        // against the last Python implementation. The PR-mode approval
        // gate is unchanged: medium/high-risk patches stop the flow
        // before anything is applied, committed, or pushed. Usage
        // errors keep Click's `Error: {message}` line without the usage
        // block (Phase 2 precedent).
        "autofix" => ExitCode::from(aethyme_quality::autofix_cli::run(&args[1..])),
        other => unknown_subcommand(other),
    }
}

/// The stable banner identity, excluding build time.
fn build_banner() -> String {
    format!("aethyme {}", aethyme_engine::build_identity::current())
}

/// Crate version plus the source identity and build time captured by build.rs.
fn print_version() {
    let build_date = env!("AETHYME_BUILD_DATE");
    println!("{} build_date={build_date}", build_banner());
}

// ── explore ─────────────────────────────────────────────────────────────────
//
// In-process engine call via the shared front end. Explore reads the redb
// graph store directly, so it neither needs nor starts the engine daemon.

#[cfg(test)]
mod compatibility_command_tests {
    use super::{
        ParsedCommand,
        repository_upgrade::{CommandCapability, InvocationSurface},
    };

    fn capability(args: &[&str]) -> Option<CommandCapability> {
        let args = args
            .iter()
            .map(|arg| (*arg).to_string())
            .collect::<Vec<_>>();
        let args = super::resolve_spelling(args).ok()?;
        ParsedCommand::parse(&args)
            .unwrap()
            .compatibility_capability
    }

    fn surface(args: &[&str]) -> Option<InvocationSurface> {
        let args = args
            .iter()
            .map(|arg| (*arg).to_string())
            .collect::<Vec<_>>();
        let args = super::resolve_spelling(args).ok()?;
        ParsedCommand::parse(&args).unwrap().invocation_surface
    }

    #[test]
    fn parsed_commands_cover_every_compatibility_capability() {
        let cases = [
            (&["broker", "status"][..], CommandCapability::DiagnosticRead),
            (
                &["broker", "advanced", "exec-status", "--session", "7"][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &["broker", "gc", "storage"][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &["broker", "gc", "storage", "apply"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "gc", "abandon", "--confirm", "aabb"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "gc", "forget-abandoned", "--confirm", "aabb"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &[
                    "broker",
                    "gc",
                    "storage",
                    "identity",
                    "plan",
                    "/state/host-operations.db",
                    "/worktrees/repo",
                ][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &[
                    "broker",
                    "gc",
                    "storage",
                    "identity",
                    "apply",
                    "/state/host-operations.db",
                    "/worktrees/repo",
                    "--confirm",
                    "old:new",
                ][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "status", "readiness", "--require", "agent-ready"][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &["broker", "advanced", "integration", "reconcile", "--apply"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "advanced", "checkpoint", "plan", "--session", "7"][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &[
                    "broker",
                    "advanced",
                    "checkpoint",
                    "apply",
                    "--session",
                    "7",
                ][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "submit", "--session", "7"][..],
                CommandCapability::SessionContinuation,
            ),
            (
                &["broker", "advanced", "hooks", "pre-commit"][..],
                CommandCapability::ManagedPreCommit,
            ),
            (
                &["broker", "start", "--task", "work"][..],
                CommandCapability::NewSession,
            ),
            (
                &["broker", "advanced", "issues", "upsert"][..],
                CommandCapability::SharedMutation,
            ),
            (&["upgrade", "plan"][..], CommandCapability::Upgrade),
        ];

        for (args, expected) in cases {
            assert_eq!(
                capability(args),
                Some(expected),
                "unexpected capability for {args:?}"
            );
        }
    }

    #[test]
    fn service_transport_has_no_repository_compatibility_side_effects() {
        for action in ["serve", "ping"] {
            assert_eq!(
                capability(&["broker", "advanced", "service", action, "/tmp/private"]),
                None
            );
            assert_eq!(
                surface(&["broker", "advanced", "service", action, "/tmp/private"]),
                None
            );
        }
    }

    #[test]
    fn compatibility_is_scoped_to_the_existing_broker_boundary() {
        assert_eq!(
            capability(&["broker", "start", "--reuse"]),
            Some(CommandCapability::NewSession)
        );
        assert_eq!(
            capability(&["broker", "start", "--adopt"]),
            Some(CommandCapability::NewSession)
        );
        assert_eq!(capability(&["explore"]), None);
    }

    #[test]
    fn contract_check_skips_repository_compatibility_preflight() {
        assert_eq!(capability(&["broker", "check-contract"]), None);
        assert_eq!(surface(&["broker", "check-contract"]), None);
    }

    #[test]
    fn invoking_surface_is_identified_before_compatibility_rendering() {
        for (args, expected) in [
            (
                &["broker", "advanced", "hooks", "pre-commit"][..],
                InvocationSurface::Hook,
            ),
            (&["broker", "status"][..], InvocationSurface::BrokerCommand),
            (&["upgrade", "plan"][..], InvocationSurface::UpgradeCommand),
            (
                &["broker", "advanced", "gh", "--session", "7"][..],
                InvocationSurface::CoordinatedOperation,
            ),
            (
                &["broker", "advanced", "operations"][..],
                InvocationSurface::CoordinatedOperation,
            ),
        ] {
            assert_eq!(
                surface(args),
                Some(expected),
                "unexpected surface: {args:?}"
            );
        }
    }

    #[test]
    fn degraded_repository_lanes_match_command_semantics() {
        let cases = [
            (
                &[
                    "broker",
                    "advanced",
                    "integration",
                    "reconcile",
                    "--dry-run",
                ][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &["broker", "advanced", "integration", "reconcile", "--apply"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "advanced", "report", "capture"][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &["broker", "advanced", "report", "file"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "advanced", "git", "--session", "7"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "finish", "--session", "7"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "finish", "close", "--session", "7"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "advanced", "hooks", "pre-commit"][..],
                CommandCapability::ManagedPreCommit,
            ),
            (
                &["broker", "advanced", "advisories", "list"][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &["broker", "advanced", "advisories", "show", "7"][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &["broker", "advanced", "advisories", "ack", "7"][..],
                CommandCapability::RecoveryWrite,
            ),
            (
                &["broker", "advanced", "watch", "pr", "list"][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &["broker", "advanced", "watch", "pr", "poll", "--id", "7"][..],
                CommandCapability::SessionContinuation,
            ),
            (
                &["broker", "advanced", "deliveries", "list"][..],
                CommandCapability::DiagnosticRead,
            ),
            (
                &["broker", "advanced", "deliveries", "claim"][..],
                CommandCapability::SharedMutation,
            ),
        ];
        for (args, expected) in cases {
            assert_eq!(
                capability(args),
                Some(expected),
                "unexpected lane: {args:?}"
            );
        }
    }
}
