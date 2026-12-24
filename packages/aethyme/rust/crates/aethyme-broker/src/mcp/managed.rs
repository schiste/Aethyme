//! Managed MCP servers: host entries agents are made to start through
//! `aethyme mcp connect`.
//!
//! An agent does not choose how a server starts: its host reads a
//! configuration and spawns the command it finds there. Enforcement is
//! therefore two mechanisms that share one matcher, [`MatchSet::managed_match`]:
//! - config repair ([`super::repair`]) rewrites agent configuration entries
//!   whose command matches a managed entry;
//! - launcher interception ([`super::intercept`]) puts shims named after the
//!   package-manager launchers (and each `match_executables` name) first in
//!   `PATH`, so a matching invocation lands in `connect` whatever started it.
//!
//! Only the host file (`<host state>/mcp/services.toml`) can mark an entry
//! managed:
//!
//! ```toml
//! [[servers]]
//! name = "example-devtools"
//! argv = ["npx", "-y", "example-devtools-mcp"]
//! managed = true
//! match_packages = ["example-devtools-mcp"]   # a version suffix is ignored
//! match_executables = ["example-devtools-mcp"] # basenames
//! repair = "auto"                              # or "report"
//! ```
//!
//! The matcher recognises the launcher shapes [`super::resolve`] parses
//! (`npx [-y] X`, `npm exec X`, `pnpm exec X`) and the ones it only reports
//! (`pnpm dlx X`, `pnpx X`, `bunx X`, `bun x X`, `yarn dlx X`), the same
//! behind `env [NAME=VALUE ...]`, behind a `node <launcher script>`
//! interpreter, and inside `sh -c "<one simple command>"` when that string
//! parses without any shell syntax. A direct program matches by basename.
//! `aethyme mcp connect ...` never matches. Nothing is executed or read to
//! decide a match.

use super::config::{Loaded, Scope};
use super::resolve::parse_spec;
use serde::{Deserialize, Serialize};

mod caller_args;
mod classify;
mod command;
mod env;
mod invocation;
mod launcher_scan;
mod match_entry;
mod match_set;
mod modes;
mod routing;
mod spec;
mod validate;

pub use caller_args::{apply_caller, replaceable_spec, without_base_options};
use classify::{Invocation, basename, direct, launcher_script, launcher_start};
pub use command::simple_command;
use env::classify;
use launcher_scan::{npx_like, pnpm_exec, scan_launcher};
pub use match_entry::MatchEntry;
use spec::valid_executable;
pub use spec::{package_name, package_version};
pub use validate::validate_spec;

/// Launchers the interception shims are named after.
pub const LAUNCHERS: &[&str] = &["npx", "npm", "pnpm", "pnpx", "bunx", "yarn"];

/// How far nested wrappers (`env`, `sh -c`, `node <script>`) are followed.
const MAX_WRAPPER_DEPTH: u8 = 4;

/// Whether `aethyme mcp repair --apply --auto` rewrites the entry's matches
/// (`auto`), or only reports them (`report`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairMode {
    #[default]
    Auto,
    Report,
}

/// Which arguments a managed server gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArgsMode {
    /// The entry's argv (program resolution and base arguments) followed by
    /// the caller's arguments; they are part of the sharing key.
    #[default]
    Caller,
    /// The entry's argv only. A caller whose arguments differ is not routed
    /// through `connect`.
    Pinned,
}

/// A validated managed specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManagedSpec {
    /// Package names without a version.
    pub match_packages: Vec<String>,
    /// Program basenames.
    pub match_executables: Vec<String>,
    pub repair: RepairMode,
    pub args: ArgsMode,
    /// Options every caller gets before its own (`args = "caller"` only).
    pub base_args: Vec<String>,
}

/// The managed fields of one raw entry, before validation.
pub struct RawSpec<'a> {
    pub managed: bool,
    pub match_packages: &'a [String],
    pub match_executables: &'a [String],
    pub repair: Option<RepairMode>,
    pub args: Option<ArgsMode>,
    pub base_args: &'a [String],
    /// The entry's argv (already checked non-empty).
    pub argv: &'a [String],
}

/// `(field, code, message)` of a refused managed specification.
pub type SpecError = (&'static str, &'static str, String);

/// Every managed entry: what the matcher, the shims and repair read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MatchSet {
    pub entries: Vec<MatchEntry>,
}

/// What matched, and how.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManagedMatch {
    /// The managed entry's name.
    pub name: String,
    /// `package` or `executable`.
    pub kind: &'static str,
    /// The package or executable name that matched (never an argument value).
    pub matched: String,
    /// The launcher form, when one was recognised.
    pub launcher: Option<&'static str>,
    pub repair: RepairMode,
    /// The caller's arguments after the package or program (never printed).
    #[serde(skip)]
    pub caller_args: Vec<String>,
    /// The caller's package spec as written, when a package matched.
    #[serde(skip)]
    pub caller_spec: Option<String>,
}

/// Arguments that mean a person is asking the program something: such a
/// call is never routed to a server.
pub const INTERACTIVE_ARGUMENTS: &[&str] = &["--help", "-h", "--version"];

/// What to do with a match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Start through `connect` with these caller arguments and, when the
    /// caller pins a version the entry does not, that package spec.
    Connect {
        caller_args: Vec<String>,
        caller_package: Option<String>,
    },
    /// Leave the call alone, for this reason (`interactive_arguments`,
    /// `arguments_differ`, `version_differs`).
    Decline(&'static str),
}
