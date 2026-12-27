//! `aethyme mcp repair --front-door`: render the agent configuration entries
//! that point an agent at the front door ([`super::front_door`]).
//!
//! What it writes, per agent (Codex `config.toml`, Claude `~/.claude.json`):
//! - for each `--server NAME`, the agent's entry `NAME` becomes a URL entry
//!   for `http://127.0.0.1:<port>/mcp/NAME` with the bearer token: Codex
//!   `url` plus `bearer_token_env_var = "AETHYME_MCP_TOKEN"` (or, with
//!   `--literal-token`, `http_headers`), Claude `{"type": "http", "url",
//!   "headers"}` (`${AETHYME_MCP_TOKEN}` expansion, or the literal token);
//! - with `--repo-entry`, the entry it replaces is kept under `NAME-repo`
//!   exactly as it was (a stdio server started per agent, in the agent's own
//!   checkout), for the tools that act on the checkout and must not run in a
//!   shared server;
//! - with `--replace-plugin-playwright`, a user entry `playwright` behind the
//!   front door, and the plugin-provided Playwright disabled (Codex
//!   `[plugins."playwright@claude-plugins-official"] enabled = false`,
//!   Claude `enabledPlugins` in `~/.claude/settings.json`).
//!
//! Safety is [`super::repair`]'s: a file that does not parse is reported and
//! never written; formatting and key order are kept (TOML through a
//! format-preserving editor, JSON by replacing byte ranges); the original goes
//! to a 0600 backup under `<host state>/mcp/repair-backups/` before any write;
//! the write is compare-and-swap with retries. Nothing is silent: `--check`
//! (the default) prints the exact diff of each file and writes nothing. The
//! diff masks every value under `env`, `headers`, `http_headers` and
//! `env_http_headers`, and the value of a flag whose name suggests a secret,
//! so a credential in an existing entry never reaches the terminal.
//!
//! An existing entry that is already a URL entry for another address is never
//! replaced (`existing_remote_entry`); a Claude project-scoped entry of the
//! same name shadows the user-scoped one and is reported, not edited.

use super::front_door::{DEFAULT_PORT, TOKEN_ENV, TokenStore};
use super::json_span::{self, Edit, Kind, Node};
use super::repair::{self, Locations, Target, TargetKind};
use super::telemetry::{self, Event};
use serde::Serialize;
use serde_json::{Value, json};
use similar::TextDiff;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

mod apply;
mod claude_settings;
mod claude_user;
mod codex;
mod codex_url;
mod command;
mod diff;
mod json_members;
mod json_text;
mod mask_args;
mod mask_json;
mod mask_toml;
mod mask_url;
mod mask_words;
mod print;
mod process;
mod render;
mod wiring;

use apply::empty;
pub use apply::run;
use claude_settings::render_claude_settings;
use claude_user::render_claude_user;
use codex::render_codex;
use codex_url::{fill_codex_url, fill_codex_url_like};
pub use command::run_command;
#[cfg(test)]
use diff::masked;
pub use diff::masked_diff;
use diff::targets;
use json_members::{append_members, claude_entry};
use json_text::{is_multiline, parse_json, pretty};
use mask_args::{mask_arg_list, mask_args};
#[cfg(test)]
pub use mask_json::mask_url_for_tests;
use mask_json::{hide_toml, mask_json_value};
use mask_toml::mask_toml;
use mask_url::mask_text;
#[cfg(test)]
use mask_url::mask_url;
#[cfg(test)]
pub use mask_url::{mask_arg_for_tests, masked_for_tests};
use mask_words::{long_flag_name, secretive, strict_flag};
use print::{print_text, valid_entry_name};
use process::process;
pub use process::record;
pub use render::render;
use render::toml_error;
use wiring::change;

/// The Claude plugin (and Codex plugin table) key of the marketplace Playwright.
pub const PLAYWRIGHT_PLUGIN: &str = "playwright@claude-plugins-official";

/// The user entry that replaces it.
pub const PLAYWRIGHT_ENTRY: &str = "playwright";

pub const SCHEMA: &str = "aethyme.mcp-front-door-wiring/v1";

/// What to render.
#[derive(Debug, Clone)]
pub struct Wiring {
    /// Agent entry names to move behind the front door.
    pub servers: Vec<String>,
    pub repo_entry: bool,
    pub replace_plugin_playwright: bool,
    pub port: u16,
    /// The token to write literally (`--literal-token`), else the entries
    /// read `$AETHYME_MCP_TOKEN`.
    pub literal_token: Option<String>,
}

/// One edit, named without any value from the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub entry: String,
    /// `set_front_door_url`, `keep_stdio_entry`, `add_front_door_url`,
    /// `disable_plugin`.
    pub action: &'static str,
    /// `would_change`, `changed`, `unchanged`, `refused`, `note`.
    pub state: &'static str,
    pub reason: Option<&'static str>,
}

/// What happened to one file.
#[derive(Debug, Clone, Serialize)]
pub struct FileResult {
    pub agent: &'static str,
    pub file: PathBuf,
    /// `absent`, `scanned`, `repaired`, `parse_error`, `unreadable`,
    /// `refused_symlink`, `refused_loose_permissions`, `contended`,
    /// `write_failed`.
    pub state: &'static str,
    pub detail: Option<String>,
    pub changes: Vec<Change>,
    pub backup: Option<PathBuf>,
    /// The unified diff, secrets masked (empty when nothing would change).
    pub diff: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub mode: &'static str,
    pub port: u16,
    pub token_delivery: &'static str,
    pub token_file: Option<PathBuf>,
    pub files: Vec<FileResult>,
    pub changed: usize,
}

// ---------------------------------------------------------------------------
// Rendering

/// Which file a renderer edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Codex,
    ClaudeUser,
    ClaudeSettings,
}

const LAUNCH_KEYS: [&str; 5] = ["command", "args", "env", "env_vars", "cwd"];

/// Where a kept entry's tables sort: after everything the file has.
const KEPT_POSITION_BASE: usize = 1_000_000;

const MASK_ALL_VALUES: [&str; 4] = ["env", "headers", "http_headers", "env_http_headers"];

// ---------------------------------------------------------------------------
// Running

/// Where each file is.
#[derive(Debug, Clone)]
pub struct Files {
    pub locations: Locations,
    pub claude_settings: Option<PathBuf>,
}

// ---------------------------------------------------------------------------
// Command line

pub const USAGE: &str = "\
  aethyme mcp repair --front-door [--check|--apply] [--server <entry>]...
                     [--repo-entry] [--replace-plugin-playwright]
                     [--literal-token] [--port <n>] [--agent codex|claude]
                     [--codex-config <path>] [--claude-config <path>]
                     [--claude-settings <path>] [--json]
      Point agent entries at the front door (`aethyme mcp front-door`): each
      --server <entry> (opt in one at a time, for example mordor_staging)
      becomes a URL entry with the host bearer token. --repo-entry keeps the
      entry it replaces as <entry>-repo, a stdio server per agent for tools
      that act on the agent's checkout. --replace-plugin-playwright adds the
      user entry `playwright` and disables the marketplace plugin's.
      --check (the default) prints the exact diff of every file, with
      credentials masked, and writes nothing; --apply backs each file up
      (0600, <host state>/mcp/repair-backups/) and writes only what the diff
      shows. Without --literal-token the entries read $AETHYME_MCP_TOKEN
      (export it where the agent starts); with it the token is written into
      the agent's file.
";
