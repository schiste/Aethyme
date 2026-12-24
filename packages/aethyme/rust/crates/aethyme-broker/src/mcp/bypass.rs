//! `aethyme mcp bypass`: running managed servers that did not start
//! through `aethyme mcp connect`.
//!
//! Read-only, one snapshot within a one second budget. On Linux it reads
//! `/proc` (real argv from `cmdline`, the parent from `stat`, and the
//! environment where it is readable); on macOS one `ps` listing (pid, parent,
//! command line) and, for the candidates, the real argv and environment from
//! `KERN_PROCARGS2`; elsewhere `ps` alone, its command line split on spaces.
//!
//! Every process whose argv matches a managed entry
//! ([`super::managed::MatchSet::managed_match`]) is counted once, as:
//! - `via_connect`: it carries [`super::caller::CONNECT_MARKER`] (set by
//!   `connect` on the server it starts, and inherited by its children), or
//!   descends from `aethyme mcp connect` or the shared hub
//!   (`aethyme mcp hub serve`), or its command line is exactly the
//!   resolution `connect` last exec'd for the entry;
//! - `fallback`: it carries [`super::caller::FALLBACK_MARKER`]: `connect`
//!   could not start the server and ran the caller's own command;
//! - `bypass`: anything else.
//!
//! Only counts per entry and the matched package or executable name are
//! reported; no command line or environment value leaves this module. When
//! the snapshot cannot be taken in time the result is `inconclusive`, never
//! "none".

use super::caller::{CONNECT_MARKER, FALLBACK_MARKER};
use super::managed::MatchSet;
use super::telemetry::{self, Event, Remembered};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// The scan's budget.
pub const BUDGET: Duration = Duration::from_secs(1);

/// How far up the parent chain a process is followed.
const MAX_ANCESTORS: usize = 64;

/// A marker `connect` set on a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    Connect,
    Fallback,
}

/// One process of the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: i64,
    pub ppid: i64,
    pub argv: Vec<String>,
    /// `None` when there is no marker or the environment is unreadable.
    pub marker: Option<Marker>,
    /// Whether `argv` is the real argv. `false`: only `ps`'s command line
    /// was available (the kernel refused the process's arguments), so the
    /// process is counted `unreadable`, never `bypass`.
    pub readable: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EntryCount {
    pub name: String,
    /// Processes started around `connect`.
    pub processes: usize,
    /// Bypassing processes per matched package or executable name.
    pub matched: BTreeMap<String, usize>,
    /// Processes `connect` (or the shared hub) started.
    pub via_connect: usize,
    /// Fallback commands `connect` ran.
    pub fallback: usize,
    /// Processes that seem to match but whose argv could not be read.
    pub unreadable: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BypassReport {
    /// `complete`, or `inconclusive` with a reason.
    pub state: &'static str,
    pub reason: Option<String>,
    /// `proc`, `ps+procargs` or `ps`.
    pub source: &'static str,
    pub processes_scanned: usize,
    /// Processes whose argv could not be read; non-zero makes the result
    /// inconclusive.
    pub unreadable: usize,
    pub entries: Vec<EntryCount>,
    pub phases_ms: BTreeMap<&'static str, u64>,
    /// How to read the counts.
    pub note: &'static str,
}

/// What `via_connect` covers.
pub const NOTE: &str = "via_connect includes every descendant of a server connect or the shared \
                        hub started; fallback counts the caller's own command run by connect";

#[cfg(target_os = "macos")]
mod procargs;

mod count;
mod processes;
mod report;
mod scan;
mod snapshot;

pub use count::count;
use count::remembered_commands;
use processes::is_aethyme_starter;
pub use processes::{marker_in, parse_ps};
use report::elapsed_ms;
pub use scan::{record, scan};
#[cfg(target_os = "linux")]
use snapshot::{SOURCE, snapshot};
#[cfg(target_os = "macos")]
use snapshot::{SOURCE, snapshot};
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use snapshot::{SOURCE, snapshot};
