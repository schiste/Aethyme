//! Native `aethyme query` front end (python-retirement Phase 1).
//!
//! Replaces the delegated Click group `query symbol|deps|impact` with
//! in-process redb reads. Output is byte-compatible with the Python
//! renderers it replaces (verified by the golden corpus):
//!
//! - `symbol` text mode: `- {name} ({kind}) at {file}:{line} [score={score}]`
//! - `symbol --json-output`: the engine's search-hit JSON, pretty-printed
//!   with 2-space indent (Python did `json.dumps(engine_json, indent=2)`)
//! - `deps` / `impact`: one `- {item}` line per frontier entry
//!
//! Lives in the engine lib (same pattern as [`crate::explore_cli`]) so
//! the router binary stays a thin shell and the eventual `aethyme-cli`
//! crate move is mechanical.

use crate::cli_error::CliError;
use std::path::PathBuf;

use crate::graph::neighborhood::impact_frontier_redb;
use crate::graph::search::symbol_search_redb;
use crate::store::redb::graph_store::{GraphStore, NeighborDirection};

mod dependencies;
mod subcommands;
#[cfg(test)]
use subcommands::file_path_from_id;
use subcommands::{run_deps, run_impact, run_symbol};

const SYMBOL_LIMIT: usize = 20;

/// Run `query <subcommand> ...`. `args` excludes the leading `query`.
///
/// Errors are returned as messages; the router prints them in Click's
/// `Error: {msg}` shape with exit 1 so scripted consumers see the same
/// failure surface the Python CLI produced.
pub fn run(args: &[String]) -> Result<(), CliError> {
    // `--help` must succeed on every subcommand; handle it before the
    // strict flag parser rejects it as an unknown flag.
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("aethyme query — direct graph-store lookups");
        for subcommand in ["symbol", "deps", "impact"] {
            println!("  aethyme query {subcommand} <repo_path> <query> [--json|--json-output]");
        }
        return Ok(());
    }
    let Some(subcommand) = args.first() else {
        return Err(CliError::usage(
            "missing query subcommand (symbol | deps | impact)".to_string(),
        ));
    };
    let rest = &args[1..];
    match subcommand.as_str() {
        "symbol" => run_symbol(rest),
        "deps" => run_deps(rest),
        "impact" => run_impact(rest),
        other => Err(CliError::usage(format!(
            "unsupported query subcommand: {other}"
        ))),
    }
}

fn repo_arg(rest: &[String], usage: &str) -> Result<PathBuf, String> {
    let raw = rest.first().ok_or_else(|| usage.to_string())?;
    let path = PathBuf::from(raw);
    if !path.is_dir() {
        return Err(format!("repository path is not a directory: {raw}"));
    }
    path.canonicalize().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::file_path_from_id;

    #[test]
    fn file_id_projects_to_path() {
        assert_eq!(
            file_path_from_id("file:repo:src/auth/session.py").as_deref(),
            Some("src/auth/session.py")
        );
        assert_eq!(file_path_from_id("dir:repo:src"), None);
        assert_eq!(file_path_from_id("fn:repo:src/a.py:issue"), None);
    }

    #[test]
    fn the_library_front_end_answers_help_and_names_a_missing_subcommand() {
        let run = |args: &[&str]| {
            let owned: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            super::run(&owned)
        };
        for flag in ["--help", "-h"] {
            assert!(run(&[flag]).is_ok(), "{flag}");
        }
        let missing = run(&[]).unwrap_err();
        assert_eq!(missing.exit_code(), 2);
        assert!(missing.message().starts_with("missing query subcommand"));
    }
}
