//! Native `aethyme enhance` front end. Stdout is byte-compatible with
//! the deleted Click commands it replaced (`enhance_deploy_command` /
//! `enhance_verify_command`, `src/cli.py` before the Phase 2 flip),
//! verified by the `scripts/migration/enhance-golden.sh` stdout
//! comparison. The router dispatches here unconditionally.

use crate::deploy::{deploy, is_ok, refresh_status, summarize, verify, PolicyProvenance};
use crate::pyjson::{py_bool, Value};
use crate::telemetry::append_event;
use std::path::PathBuf;

mod verify;

use verify::run_verify;

/// Run `enhance <subcommand> ...` with `args` excluding the leading
/// `enhance`. Prints its own output/errors; returns the process exit
/// code. Templates and runtime commands are embedded, so this command does
/// not require an Aethyme source checkout.
pub fn run(args: &[String]) -> u8 {
    match args.first().map(String::as_str) {
        Some("deploy") => run_deploy(&args[1..]),
        Some("verify") => run_verify(&args[1..]),
        other => {
            eprintln!(
                "Error: unsupported enhance subcommand: {}",
                other.unwrap_or("<none>")
            );
            2
        }
    }
}

struct RepoArg {
    /// The path exactly as given (echoed in `Enhanced: {repo}`).
    given: PathBuf,
}

fn parse_repo_arg(subcommand: &str, rest: &[String]) -> Result<(RepoArg, bool), (String, u8)> {
    let mut repo: Option<String> = None;
    let mut force = false;
    let mut i = 0usize;
    while i < rest.len() {
        let arg = &rest[i];
        if arg == "--repo" {
            let Some(value) = rest.get(i + 1) else {
                return Err(("Option '--repo' requires an argument.".to_string(), 2));
            };
            repo = Some(value.clone());
            i += 2;
        } else if let Some(value) = arg.strip_prefix("--repo=") {
            repo = Some(value.to_string());
            i += 1;
        } else if arg == "--force" {
            force = true;
            i += 1;
        } else {
            return Err((format!("No such option: {arg}"), 2));
        }
    }
    let Some(repo) = repo else {
        return Err((
            format!("Missing option '--repo' for 'enhance {subcommand}'."),
            2,
        ));
    };
    let path = PathBuf::from(&repo);
    if !path.exists() {
        return Err((
            format!("Invalid value for '--repo': Directory '{repo}' does not exist."),
            2,
        ));
    }
    if !path.is_dir() {
        return Err((
            format!("Invalid value for '--repo': Directory '{repo}' is a file."),
            2,
        ));
    }
    Ok((RepoArg { given: path }, force))
}

fn run_deploy(rest: &[String]) -> u8 {
    let (repo, force) = match parse_repo_arg("deploy", rest) {
        Ok(parsed) => parsed,
        Err((message, code)) => {
            eprintln!("Error: {message}");
            return code;
        }
    };
    let actions = match deploy(&repo.given, force) {
        Ok(actions) => actions,
        Err(message) => {
            eprintln!("Error: {message}");
            return 1;
        }
    };
    for action in &actions {
        // Python: f"  {a.action:9}  {a.target.relative_path}"
        println!("  {:<9}  {}", action.action, action.relative_path);
    }
    println!("Enhanced: {}", repo.given.display());
    0
}
