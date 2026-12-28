//! Launcher interception: the guarantee behind managed servers.
//!
//! `aethyme mcp intercept install` creates a shim directory (by default
//! `<host state>/mcp/shims`) holding one symlink per launcher
//! ([`super::managed::LAUNCHERS`]) and per `match_executables` name, each
//! pointing at the `aethyme` binary, and writes the precompiled match file
//! `<host state>/mcp/intercept.match`. The owner puts the directory first in
//! `PATH` for agent hosts; nothing here edits a shell profile.
//!
//! The binary is multi-call: [`shim_main`] runs first in `main` and looks at
//! `argv[0]`'s basename before anything else is initialised (no database,
//! no configuration discovery, no Git). Invoked as `aethyme` it returns at
//! once. Invoked through a shim it reads the one small match file and tests
//! the argv with [`super::managed::MatchSet::managed_match`]:
//! - no match: `exec` the real tool (the first `PATH` hit for the name that
//!   does not resolve to this binary), with argv, environment, stdio and
//!   exit status untouched and nothing printed; none found: exit 127 with
//!   `<name>: command not found`;
//! - match: `exec aethyme mcp connect <entry> --fallback -- <real tool's
//!   absolute path> <original arguments...>`, with [`GUARD_ENV`] and
//!   [`DEPTH_ENV`] set and the shim directory removed from `PATH`, so
//!   neither `connect`, its fallback nor the server can enter a shim again.
//!
//! An unreadable or corrupt match file never blocks a launcher: the call
//! passes through and the error is counted. Telemetry adds no I/O to the
//! pass-through path: only hand-offs and errors are recorded, in
//! `<host state>/mcp/events.jsonl` (`command = "intercept"`).

use super::managed::{ArgsMode, LAUNCHERS, MatchEntry, MatchSet, RepairMode, Route};
use super::resolve::{is_executable_file, search_path};
use super::telemetry::{self, Event};
use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

mod decide;
mod guard;
mod install;
mod match_file;
mod names;
mod paths;
mod run_shim;
#[cfg(test)]
mod run_shim_tests;
mod shim_dir;
mod shim_main;
mod status;
mod uninstall;

use decide::ShimCall;
pub use decide::{Decision, ShimInput, decide};
pub use guard::{chain_hops, guard_active, next_hops};
use install::ensure_private_directory;
pub use install::{InstallReport, install, path_line};
use match_file::shim_name;
pub use match_file::{MatchFile, parse_match_file, render_match_file};
pub use names::{aethyme_target, default_shim_dir, shim_names};
use paths::canonical;
pub use paths::{find_real_tool, match_file_path, strip_path};
use run_shim::run_shim;
use shim_dir::{is_our_shim, prepare_shim_dir, sync_shims, write_private};
use shim_main::count;
pub use shim_main::shim_main;
pub use status::{InterceptStatus, ToolOrder, status};
pub use uninstall::{UninstallReport, regenerate_if_installed, uninstall};

/// The precompiled match file, under `<host state>/mcp/`.
pub const MATCH_FILE: &str = "intercept.match";

/// The default shim directory, under `<host state>/mcp/`.
pub const DEFAULT_SHIM_DIRECTORY: &str = "shims";

/// Marks a directory as one `intercept install` created.
pub const MARKER_FILE: &str = ".aethyme-mcp-shims";

/// Set on a hand-off: a shim that sees it always passes through.
pub const GUARD_ENV: &str = "AETHYME_MCP_SHIM_GUARD";

/// Hand-off depth: the second defence should the guard be dropped.
pub const DEPTH_ENV: &str = "AETHYME_MCP_SHIM_DEPTH";

/// A shim never hands off at this depth or deeper.
pub const MAX_DEPTH: u32 = 2;

/// Pass-throughs in one chain: a shim that would be the fifth gives up.
pub const HOPS_ENV: &str = "AETHYME_MCP_SHIM_HOPS";

/// The cap on [`HOPS_ENV`].
pub const MAX_HOPS: u32 = 4;

const MATCH_HEADER: &str = "aethyme-mcp-intercept 1";
