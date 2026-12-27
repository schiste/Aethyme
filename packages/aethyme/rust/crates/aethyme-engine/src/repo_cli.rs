//! Native `aethyme repo` basics (python-retirement Phase 1 closeout).
//!
//! Only the engine-facing basics live here: `ingest`, `inspect`,
//! `warm`, and `engine-info`. The rest of the repo group
//! (skills deploy/compile, onboarding/agents overrides, commit hygiene,
//! telemetry, record-wrapper-invocation) is native too since the
//! Phase 3 flip — [`run`] returns [`Outcome::Delegate`] for those and
//! the router falls through to `aethyme_enhance::repo_cli`.
//!
//! Sanctioned reinterpretations (recorded in cli-surface-v1.md): the
//! transport/cache era ended, so `engine-info` now reports binary/
//! store/daemon status instead of transports; `ingest` reports engine
//! snapshot + store state instead of the Python cache key. `inspect` and
//! `warm` are byte-parity ports.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::graph_cli::{object_key_order, pretty_json, render_number};
use crate::map::RepositoryMap;

mod report;
mod subcommands;
use report::{engine_info, inspect};
use subcommands::{build_map, ingest, store_path, warm};

/// Result of dispatching a repo subcommand.
pub enum Outcome {
    Handled(Result<(), String>),
    /// Not a flipped subcommand — the router should delegate to Python.
    Delegate,
}

/// Run `repo <subcommand> ...`. `args` excludes the leading `repo`.
pub fn run(args: &[String]) -> Outcome {
    let Some(subcommand) = args.first() else {
        return Outcome::Delegate;
    };
    match subcommand.as_str() {
        "ingest" | "inspect" | "warm" | "engine-info" => {
            Outcome::Handled(dispatch(subcommand.clone().as_str(), &args[1..]))
        }
        _ => Outcome::Delegate,
    }
}

fn dispatch(subcommand: &str, rest: &[String]) -> Result<(), String> {
    if subcommand == "engine-info" {
        return engine_info(rest);
    }
    let repo = {
        let raw = rest
            .iter()
            .find(|a| !a.starts_with("--"))
            .ok_or_else(|| format!("usage: aethyme repo {subcommand} <repo_path>"))?;
        let path = PathBuf::from(raw);
        if !path.is_dir() {
            return Err(format!("repository path is not a directory: {raw}"));
        }
        path.canonicalize().map_err(|e| e.to_string())?
    };
    match subcommand {
        "ingest" => ingest(&repo),
        "inspect" => inspect(&repo, rest),
        "warm" => warm(&repo),
        _ => unreachable!("gated by run()"),
    }
}
