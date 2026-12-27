//! `aethyme mcp connect <name>`: become the server.
//!
//! The resolved argv replaces this process (`exec`), so the agent's stdio is
//! the server's stdio and no extra process stays alive: the server keeps the
//! pid the agent spawned. Everything `connect` prints goes to stderr; stdout
//! belongs to the protocol.
//!
//! When anything fails before the exec (a usage error, a missing, refused or
//! untrusted entry, a failed resolution or pre-flight check, even a panic),
//! `connect` prints why and exits non-zero, unless `--fallback -- <command...>`
//! was given: then it execs that command instead, with the caller's
//! environment, so an agent is never blocked by `aethyme mcp`. What can be
//! checked before the exec (the program and its interpreter exist and are
//! executable, a kept shell shim's `node` is on the server's `PATH`) is
//! checked, because after the exec no fallback is possible.

use super::checkouts::GitCheckouts;
use super::config::{self, Entry, Mode, Scope, Sources, Transport};
use super::http::Ended;
use super::hub_client::{self, Attach, HttpAttach};
use super::key::{self, Caller, CopyKind, Plan};
use super::resolve::{is_executable_file, is_shell, read_shebang, search_path};
use super::telemetry::{self, Event};
use crate::exit_status;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

mod args;
mod failure;
mod preflight;
mod recorder;
mod run_inner;

use args::entry_name;
pub use args::{ConnectArgs, Fallback, parse_args, scan_fallback};
use failure::{exec_fallback, fail, injected_panic};
pub use preflight::{preflight, record_name, server_command};
use recorder::Recorder;
use run_inner::run_inner;

/// Run `connect`. Returns only when no process image replaced this one. A
/// panic anywhere before the exec still runs the fallback.
pub fn run(args: &[String]) -> u8 {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_inner(args))) {
        Ok(code) => code,
        Err(_) => {
            let name = entry_name(args);
            eprintln!("aethyme mcp: {name}: internal error before the server started");
            match scan_fallback(args) {
                Some(fallback) => {
                    Recorder::new(&name).record("fallback", Some("panic"), None, true);
                    exec_fallback(&name, &fallback)
                }
                None => exit_status::FAILED,
            }
        }
    }
}
