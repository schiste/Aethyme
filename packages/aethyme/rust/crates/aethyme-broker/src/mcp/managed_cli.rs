//! The managed-server commands: `manage`, `intercept`, `repair`, `bypass`,
//! and the `managed` section of `status --json`.

use super::bypass;
use super::config::{self, Loaded, Scope};
use super::intercept;
use super::managed::{ArgsMode, MatchSet, RepairMode};
use super::repair;
use crate::exit_status;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

mod bypass_command;
mod edit;
mod host;
mod intercept_command;
mod intercept_status;
mod manage;
mod manage_add;
mod manage_remove;
mod output;
mod parsing;
mod refresh;
mod repair_command;
mod status;

use bypass_command::print_bypass_text;
pub use bypass_command::run_bypass;
use edit::{edit_host_file, servers_mut, string_array};
use host::{host_file, host_or_error, load_host};
pub use intercept_command::run_intercept;
use intercept_status::{intercept_status, intercept_uninstall, print_intercept_text};
use manage::entries_json;
pub use manage::run_manage;
use manage_add::manage_add;
use manage_remove::manage_remove;
use output::{elapsed_ms, json_requested, print_json, report_error};
use parsing::parse;
use refresh::{find_server, print_refresh_text, refresh_interception};
pub use repair_command::run_repair;
pub use status::{print_status_text, status_value};

pub const MANAGE_SCHEMA: &str = "aethyme.mcp-manage/v1";
pub const INTERCEPT_SCHEMA: &str = "aethyme.mcp-intercept/v1";
pub const REPAIR_SCHEMA: &str = "aethyme.mcp-repair/v1";
pub const BYPASS_SCHEMA: &str = "aethyme.mcp-bypass/v1";

/// Appended to `aethyme mcp --help`.
pub const USAGE: &str = "
Managed servers (host file only: managed = true, match_packages,
match_executables, repair = auto|report, args = caller|pinned, base_args):
  aethyme mcp manage list [--json]
  aethyme mcp manage add <name> --package <pkg> [--package ...]
                         [--executable <name> ...] [--repair auto|report]
                         [--args caller|pinned] [--json]
  aethyme mcp manage remove <name> [--json]
      List, mark or unmark managed entries in <host state>/mcp/services.toml
      (edited in place, formatting kept). A new entry starts as
      `npx -y <first package>`. Refreshes the shims when interception is on.
      args = caller (default): argv ends at the package or program, then
      base_args (options only), then the caller's arguments (an option
      already in base_args is not repeated); part of the key. pinned: argv
      only, and a caller with other arguments is left alone.
  aethyme mcp connect <name> --caller-args <n> [--caller-package <spec>]
                      --fallback -- <command...>
      The form interception and repair write: the last <n> words of the
      fallback command are the caller's arguments (without --fallback, the
      <n> words after `--`); --caller-package replaces the entry's package
      spec with the caller's pinned version.
  aethyme mcp intercept install [--dir <path>] [--json]
  aethyme mcp intercept uninstall [--json]
  aethyme mcp intercept status [--json]
      Shims named after npx, npm, pnpm, pnpx, bunx, yarn and each managed
      executable, pointing at aethyme: a matching call from an agent host
      becomes `aethyme mcp connect <name> --caller-args <n> --fallback --
      <real launcher> <args>`; anything else (and --help, -h, --version, a
      terminal on stdin) runs the real tool untouched. Prints the PATH line
      to add for agent hosts; never edits a shell profile.
  aethyme mcp repair [--check|--apply] [--auto] [--agent codex|claude]
                     [--codex-config <path>] [--claude-config <path>] [--json]
      Find agent configuration entries (Codex config.toml, ~/.claude.json,
      a repository's .mcp.json) that start a managed server without
      connect, or whose aethyme path is gone; --apply rewrites only those
      to the absolute aethyme (backup, compare-and-swap, formatting kept).
      --auto: only repair = \"auto\" entries, only the Codex TOML file. A
      tracked .mcp.json is only reported. Prints names, never values.
  aethyme mcp bypass [--json]
      Running processes that match a managed entry, counted per entry as
      via_connect (descendants included), fallback or bypass (1 s budget;
      inconclusive when the process table or a candidate cannot be read).
";
