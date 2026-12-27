//! What `aethyme mcp` did and how long each phase took, under
//! `<host state>/mcp/`.
//!
//! - `events.jsonl`: one line per `connect` or `resolve`: outcome (`exec`,
//!   `fallback`, `error`, `resolved`, `unresolved`), the failure reason code,
//!   the chosen copy, the short key and per-phase milliseconds. Kept to the
//!   newest [`KEEP_EVENTS`] lines once it passes [`MAX_EVENTS_BYTES`].
//!   `status` summarizes it per entry.
//! - `resolved/<record>.json`: the last stable-copy resolution of each entry
//!   (argv and executable identity), so a changed executable is reported.
//!
//! Recording is best effort: a failure to write never stops a server from
//! starting. Neither file holds environment values.

use super::resolve::{ExecutableIdentity, identity_changes};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

mod events;
mod read;
mod remembered;

use events::ensure_private_directory;
pub use events::{append, now_ms};
pub use read::{read_events, summarize};
pub use remembered::{compare_and_remember, remembered_path};

pub const EVENTS_FILE: &str = "events.jsonl";
pub const RESOLVED_DIRECTORY: &str = "resolved";
pub const MAX_EVENTS_BYTES: u64 = 1024 * 1024;
pub const KEEP_EVENTS: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub at_ms: u64,
    pub command: String,
    pub name: String,
    pub outcome: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub copy: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub phases_ms: BTreeMap<String, u64>,
    /// A repository entry of the same name was ignored for the host entry.
    #[serde(default)]
    pub shadowed: bool,
    /// The fallback command was run.
    #[serde(default)]
    pub fallback: bool,
    /// Problems that did not stop the command (`key_secret_unavailable`,
    /// `hub_fallback:<reason>`, ...).
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Counters for one entry name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Counters {
    pub events: u64,
    /// Per outcome: `exec`, `exec_failed`, `fallback`, `error`, `resolved`,
    /// `unresolved`.
    pub outcomes: BTreeMap<String, u64>,
    /// Failures (fallbacks, errors, unresolved) per reason code.
    pub failure_reasons: BTreeMap<String, u64>,
    pub resolve_ms_p50: Option<u64>,
    pub resolve_ms_max: Option<u64>,
    pub last_at_ms: Option<u64>,
    pub last_copy: Option<String>,
    pub last_key: Option<String>,
    /// Connects where a repository entry of the same name was ignored.
    pub shadowed_repository_entries: u64,
    /// Warnings per code.
    pub warnings: BTreeMap<String, u64>,
}

/// A remembered stable-copy resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remembered {
    pub argv: Vec<String>,
    pub identity: ExecutableIdentity,
    pub at_ms: u64,
}

/// How the current resolution compares with the remembered one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub first_seen: bool,
    /// `argv`, `path`, `content`, `shebang`, `interpreter`.
    pub changes: Vec<&'static str>,
    pub previous_at_ms: Option<u64>,
}
