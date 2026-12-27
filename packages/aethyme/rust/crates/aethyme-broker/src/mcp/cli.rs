//! `aethyme mcp`: the command group.
//!
//! `--json` prints one object whose `schema` names its shape
//! (`aethyme.mcp-<command>/v1`); a refusal is `aethyme.mcp-error/v1` with
//! `code` and `message`. `connect` has no JSON form: its stdout is the
//! server's.

use super::checkouts::GitCheckouts;
use super::config::{self, Entry, Loaded, Sources};
use super::connect;
use super::key::{self, Caller, CopyKind};
use super::telemetry::{self, Event};
use crate::exit_status;
use serde_json::{Value, json};
use std::time::Instant;

mod config_print;
mod hub;
mod options;
mod output;
mod print;
mod resolve;
mod status;
mod trust;

use config_print::run_config_print;
pub use config_print::{config_snippet, connect_args};
use hub::run_hub;
use options::{load_for, parse_options};
use output::{elapsed_ms, json_requested, report_error};
use print::{print_plan_text, scope_name, serde_name, shell_words};
use resolve::run_resolve;
use status::run_status;
use trust::run_trust;

pub const RESOLVE_SCHEMA: &str = "aethyme.mcp-resolve/v1";
pub const STATUS_SCHEMA: &str = "aethyme.mcp-status/v1";
pub const ERROR_SCHEMA: &str = "aethyme.mcp-error/v1";
pub const TRUST_SCHEMA: &str = "aethyme.mcp-trust/v1";

pub const USAGE: &str = "\
aethyme mcp — start MCP servers without launcher chains (opt-in)

Entries live in <host state>/mcp/services.toml and, per repository, in
.aethyme/mcp.toml (schema = 1, one [[servers]] table each): name, mode
(shared|direct), transport (stdio|http), argv, cwd, env_file, env_inherit
(default|none), env_allow, source, flavour, allow_cached. Paths must name
stable copies: an entry pointing into a broker session worktree is
refused, because sessions are cleaned up. A host entry always wins over a
repository entry of the same name; repository entries may only name paths
inside their repository and run only after `aethyme mcp trust`. Nothing is
written to any agent configuration; the owner pastes the snippet `config
print` shows.

Usage:
  aethyme mcp headless-devtools <absolute-path-to-chrome-devtools-mcp> [idle-seconds]
      Isolated stdio server with up to three host slots and native idle close
      (default 300 seconds, requires --idleTimeout support). No attachments.
  aethyme mcp resolve <name> [--from-worktree] [--json]
      Resolve the entry's launcher chain (pnpm exec, npm exec, npx) to the
      installed executable and print the direct argv, the executable's
      identity (path, size, mtime, script interpreter), the chosen copy and
      the key. Runs nothing and never downloads: when no installed copy is
      found offline it says so, keeps the declared argv and exits 6. A
      changed executable since the last resolution is reported.
  aethyme mcp connect <name> [--from-worktree] [--fallback-cwd <dir>]
                      [--fallback -- <command...>]
      Replace this process with the resolved server (exec): stdio passes
      straight through and no extra process remains. Inside a broker session
      worktree it uses that worktree's copy when its `source` or lockfiles
      differ from the stable copy, or with --from-worktree; otherwise the
      stable copy. It prints `aethyme mcp: using <stable|worktree> copy, key
      <short>` on stderr. Any failure before the exec exits non-zero, unless
      --fallback is given: then the fallback command runs instead (in
      --fallback-cwd when given), so an agent is never blocked.
  aethyme mcp trust [--repo <path>] [--yes --digest <sha256>] [--json]
      Print what the repository's .aethyme/mcp.toml declares (each entry's
      argv, cwd, env_file, env_allow) and its sha256, then trust that exact
      file on this host after a typed confirmation on a terminal, or with
      --yes --digest <the printed sha256>. Any change needs trust again.
  aethyme mcp status [--json]
      Every entry with its resolution, identity, chosen copy and key,
      refused, shadowed and untrusted entries, and per-entry counters from
      <host state>/mcp/events.jsonl (outcomes, failure reasons, resolve
      time). Writes nothing but the per-host key secret on first use.
  aethyme mcp config print --agent codex|claude [--name <name>]
      Print the configuration snippet for each entry (or one) in that
      agent's format: `aethyme mcp connect <name> --fallback -- <argv>`.
      Prints only; never writes a file.
  aethyme mcp hub serve|launch <directory>
      Internal: the shared hub for mode = shared stdio entries, launched
      detached by the first `connect` that needs it (never at boot). One
      upstream server per key, multiplexed; it exits when nothing has used
      it for a while. A client that cannot share starts a private server.
  aethyme mcp hub service install|uninstall|status [--json]
      macOS only, explicit and per user: install writes
      ~/Library/LaunchAgents/dev.aethyme.mcp-hub.plist and loads it. That
      hub runs outside any agent's sandbox, so it never runs a command a
      client sends: `connect` names the server, and the hub refuses
      sandboxed peers, reads trusted configuration itself and runs only a
      trusted entry. `connect` uses it when it is installed and current.
      uninstall removes it. status shows the unit, launchd and hub.
";

pub fn run(args: &[String]) -> u8 {
    let Some((command, rest)) = args.split_first() else {
        print!(
            "{USAGE}{}{}{}",
            super::front_door_host::USAGE,
            super::front_door_wiring::USAGE,
            super::managed_cli::USAGE
        );
        return exit_status::USAGE;
    };
    // Help anywhere before `--` answers help and does nothing else, so the
    // router can pass any `mcp ... --help` line through unchanged.
    if command == "help"
        || args
            .iter()
            .take_while(|arg| *arg != "--")
            .any(|arg| arg == "-h" || arg == "--help")
    {
        print!(
            "{USAGE}{}{}{}",
            super::front_door_host::USAGE,
            super::front_door_wiring::USAGE,
            super::managed_cli::USAGE
        );
        return exit_status::SUCCESS;
    }
    match command.as_str() {
        "connect" => connect::run(rest),
        "resolve" => run_resolve(rest),
        "status" => run_status(rest),
        "trust" => run_trust(rest),
        "hub" => run_hub(rest),
        "front-door" => super::front_door_host::run(rest),
        "headless-devtools" => super::headless::run(rest),
        "manage" => super::managed_cli::run_manage(rest),
        "intercept" => super::managed_cli::run_intercept(rest),
        "repair" => super::managed_cli::run_repair(rest),
        "bypass" => super::managed_cli::run_bypass(rest),
        "config" => match rest.split_first() {
            Some((sub, tail)) if sub == "print" => run_config_print(tail),
            _ => report_error(
                json_requested(rest),
                "usage",
                "use `aethyme mcp config print --agent codex|claude`",
                exit_status::USAGE,
            ),
        },
        other => report_error(
            json_requested(rest),
            "usage",
            &format!("unknown subcommand {other:?}; see `aethyme mcp --help`"),
            exit_status::USAGE,
        ),
    }
}
