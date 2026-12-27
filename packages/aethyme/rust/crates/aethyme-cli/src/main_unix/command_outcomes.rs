//! Exit codes, errors and metrics shared by dispatched commands.

use super::*;

/// Map a typed engine front-end error onto a process exit code.
///
/// Usage errors (unknown flag, missing subcommand, bad arity) exit 2,
/// matching the unknown-subcommand and `explore` paths. Runtime
/// failures (missing store, unreadable path, target not found) exit 1.
/// A caller can therefore tell "I invoked this wrong" from "the work
/// failed" without string-matching stderr.
fn report_cli_error(error: aethyme_engine::cli_error::CliError) -> u8 {
    eprintln!("Error: {error}");
    error.exit_code()
}

pub(super) fn cli_result_code(result: Result<(), aethyme_engine::cli_error::CliError>) -> u8 {
    result.err().map_or(0, report_cli_error)
}

/// Run an engine-dispatched command (`explore`, `graph`, `task`, `query`,
/// `facts`, `analyze`) and record its `command-metrics.jsonl` row with the
/// phase spans the engine opened. `args` starts at the command word.
pub(super) fn measured_engine_command(args: &[String], run: impl FnOnce() -> u8) -> ExitCode {
    ExitCode::from(aethyme_broker::cli::measure_engine_command(args, run))
}

/// Unknown subcommand. Until python-retirement Phase 6 this fell through
/// to `python -m src.cli <subcommand>`; `src/` is deleted, so an unknown
/// name is simply an error.
pub(super) fn unknown_subcommand(subcommand: &str) -> ExitCode {
    eprintln!("aethyme: unknown subcommand '{subcommand}'");
    eprintln!("Run `aethyme --help` for the command list.");
    ExitCode::from(2)
}
