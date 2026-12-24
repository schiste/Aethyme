//! `aethyme mcp repair`: point agent configuration entries for managed
//! servers at `aethyme mcp connect`.
//!
//! It scans the Codex TOML configuration (`$CODEX_HOME/config.toml`, else
//! `~/.codex/config.toml`), the Claude JSON user configuration
//! (`~/.claude.json`, its top-level `mcpServers` and each project's
//! `mcpServers`) and, run inside a repository, that repository's
//! `.mcp.json`, for stdio server entries whose command matches a managed
//! entry ([`super::managed::MatchSet::managed_match`]) and is not already
//! `aethyme mcp connect`. `--apply` rewrites only those entries to
//! `aethyme mcp connect <name> --fallback -- <original command and args>`,
//! keeping every other key (the `env` map included) untouched.
//!
//! These files hold credentials, and one of them is rewritten often by its
//! own application, so writing is careful:
//! - nothing from the files is printed, logged or put in `--json` except
//!   server names and the command's program basename; a parse error names a
//!   line or byte offset only;
//! - a file that does not parse is reported and never written;
//! - formatting and key order are kept: TOML through a format-preserving
//!   editor, JSON by replacing only the edited values' byte ranges in the
//!   file's own indentation;
//! - before a write, the original goes to a 0600 backup under
//!   `<host state>/mcp/repair-backups/` (never beside the configuration),
//!   keeping the newest [`KEEP_BACKUPS`] per file;
//! - compare-and-swap: size, modification time and SHA-256 are recorded at
//!   read; the new content goes to a temporary file in the same directory
//!   with the original's mode, the original is checked unchanged right
//!   before the `rename`, and on a change the attempt is discarded and
//!   retried, at most [`ATTEMPTS`] times, then reported `contended` with
//!   nothing written;
//! - a symlinked configuration is followed only when its target is inside
//!   `HOME`;
//! - a repository's tracked `.mcp.json` is never written (that is a commit
//!   the owner makes): its matches are reported only.

use super::json_span::{self, Edit, Node};
use super::managed::{ManagedMatch, MatchSet, RepairMode, Route};
use super::resolve::is_executable_file;
use super::telemetry::{self, Event};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod backups;
mod classify;
mod fingerprint;
mod json_servers;
mod locations;
mod plan;
mod process;
mod rewrite_json;
mod rewrite_toml;
mod run;
mod servers;
mod session_start;
mod swap;
mod sweep;
mod tracked;

pub use backups::record;
pub(super) use backups::write_backup;
use classify::{is_connect, program_basename, rewrite};
pub(super) use fingerprint::{Fingerprint, fingerprint, real_path};
use json_servers::{json_document, json_servers};
use plan::plan;
use process::{finding_state, process, writable_state};
use rewrite_json::rewrite_json;
use rewrite_toml::rewrite_toml;
use run::empty_report;
pub use run::{run, run_with_hook};
use servers::{Server, servers_of, toml_line};
pub use session_start::{host_match_set, repair_on_session_start, session_start_notice};
pub(super) use swap::{backoff, swap};
pub(super) use sweep::sweep_temporaries;
use tracked::is_tracked;

/// Attempts before a write is reported `contended`.
pub const ATTEMPTS: usize = 3;

/// Backups kept per configuration file.
pub const KEEP_BACKUPS: usize = 5;

/// Backups, under `<host state>/mcp/`.
pub const BACKUP_DIRECTORY: &str = "repair-backups";

/// Host settings, under `<host state>/mcp/`: `[mcp] repair_on_session_start`.
pub const SETTINGS_FILE: &str = "settings.toml";

/// The session-start repair's budget.
pub const SESSION_START_BUDGET: Duration = Duration::from_secs(2);

/// Which configuration a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    /// Codex: `[mcp_servers.<name>]` with `command` and `args`.
    CodexToml,
    /// Claude user configuration: `mcpServers`, and `projects.*.mcpServers`.
    ClaudeUser,
    /// A repository's `.mcp.json`: `mcpServers`.
    ProjectJson,
}

/// One configuration file to scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Target {
    pub kind: TargetKind,
    pub path: PathBuf,
    /// Whether repair may write it (a tracked repository file never is).
    pub writable: bool,
    #[serde(skip)]
    pub not_writable_reason: Option<&'static str>,
}

/// Where the configurations are.
#[derive(Debug, Clone, Default)]
pub struct Locations {
    pub home: Option<PathBuf>,
    pub codex: Option<PathBuf>,
    pub claude: Option<PathBuf>,
    /// `(checkout root, .mcp.json)` when run inside a repository.
    pub project: Option<(PathBuf, PathBuf)>,
}

/// One matching server entry. Only names leave this module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub agent: &'static str,
    pub file: PathBuf,
    /// `user`, or `project #<n>` for the n-th project of a Claude user
    /// configuration (its key is a path from the file and is not shown).
    pub scope: String,
    pub server: String,
    /// The managed entry it matched.
    pub entry: String,
    /// The program's basename.
    pub program: String,
    /// `package` or `executable`, and its name (from the managed list).
    pub matched_kind: &'static str,
    pub matched: String,
    pub repair: RepairMode,
    /// `would_repair`, `repaired`, `report_only`, `contended`. `reason`
    /// says why an entry is only reported (`tracked_repository_file`,
    /// `repair_report`, `explicit_apply_only`, `interactive_arguments`,
    /// `arguments_differ`, `version_differs`, `arguments_not_suffix`) or
    /// that a connect entry's `aethyme` path is gone (`stale_aethyme_path`).
    pub state: &'static str,
    pub reason: Option<&'static str>,
    #[serde(skip)]
    location: Location,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Location {
    /// The Claude project key, when the entry is a project's.
    project: Option<String>,
    server: String,
    argv: Vec<String>,
    /// The `args` a repair writes (after the absolute `aethyme` command).
    new_args: Vec<String>,
}

/// What happened to one file.
#[derive(Debug, Clone, Serialize)]
pub struct FileReport {
    pub agent: &'static str,
    pub kind: TargetKind,
    pub file: PathBuf,
    /// `absent`, `scanned`, `repaired`, `parse_error`, `unreadable`,
    /// `refused_symlink`, `contended`, `write_failed`, `budget_exhausted`.
    pub state: &'static str,
    pub detail: Option<String>,
    pub writable: bool,
    pub servers: usize,
    pub already_managed: usize,
    pub findings: Vec<Finding>,
    pub backup: Option<PathBuf>,
    pub attempts: usize,
    pub phases_ms: BTreeMap<&'static str, u64>,
}

/// The whole run.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub mode: &'static str,
    pub auto: bool,
    pub managed_entries: usize,
    pub files: Vec<FileReport>,
    pub matched: usize,
    pub repaired: usize,
    pub phases_ms: BTreeMap<&'static str, u64>,
}

/// How to run.
#[derive(Debug, Clone)]
pub struct Options {
    pub apply: bool,
    /// Only entries with `repair = "auto"` are written.
    pub auto: bool,
    pub deadline: Option<Instant>,
    /// Backups go here (`<host state>/mcp/repair-backups`).
    pub backup_dir: PathBuf,
    /// The absolute `aethyme` a repaired entry runs (the stable install
    /// path, see [`super::intercept::aethyme_target`]).
    pub aethyme: PathBuf,
}

/// The most one file can take (three attempts with their backoff and
/// I/O); a file is not started with less than this left of a deadline.
pub const WORST_CASE_PER_FILE: Duration = Duration::from_millis(600);

/// Temporary files of an interrupted repair older than this are removed.
const STALE_TEMPORARY: Duration = Duration::from_secs(60);

const TEMPORARY_PREFIX: &str = ".aethyme-repair-";

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
