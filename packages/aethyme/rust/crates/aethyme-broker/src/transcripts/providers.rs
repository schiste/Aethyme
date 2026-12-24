//! Where each agent keeps its transcripts, and where an archived one goes.
//!
//! Codex writes `<codex home>/sessions/YYYY/MM/DD/rollout-<timestamp>-<uuid>.jsonl`
//! and keeps archived ones flat in `<codex home>/archived_sessions/` under the
//! same name. Codex reads `.jsonl.zst` natively (`codex unarchive` and
//! `codex resume` both accept it; `.jsonl.gz` they do not), so a Codex archive
//! is `archived_sessions/<same name>.zst`. Claude Code writes
//! `<claude home>/projects/<project-dir>/<uuid>.jsonl` and is not known to
//! read a compressed transcript, so its archive lives under Aethyme's host
//! state, mirroring the project directory, and only `aethyme transcripts
//! restore` brings it back.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

mod destinations;
mod ids;
mod layout;
mod records;
mod scan;
mod walk_claude;
mod walk_codex;
mod walker;

pub(crate) use destinations::claude_destination;
pub(crate) use destinations::codex_destination;
pub(crate) use destinations::codex_session_path_for;
pub(crate) use ids::session_id_from_file_name;
pub(crate) use ids::uuids_in;
pub(crate) use records::last_record_ms;
pub(crate) use records::modified_ms;
pub(crate) use records::transcript_cwd;
pub(crate) use scan::scan;

/// The suffix an archived transcript gains.
pub(crate) const ARCHIVE_SUFFIX: &str = ".zst";

/// Every temporary file this module writes starts with this, so a run can
/// recognise and remove what an interrupted run left behind.
pub(crate) const TEMP_PREFIX: &str = ".aethyme-transcript-";

/// Directory entries one scan may visit before it stops and says so.
const MAX_SCAN_ENTRIES: u64 = 2_000_000;

/// How much of a transcript's head is read to find its working directory.
const CWD_PROBE_BYTES: u64 = 64 * 1024;

const CWD_PROBE_LINES: usize = 16;

/// How much of a transcript's tail is read to find its last record's
/// timestamp.
pub(crate) const RECORD_TAIL_BYTES: u64 = 64 * 1024;

/// An agent whose transcripts can be archived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Codex,
    Claude,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::Codex => "codex",
            Provider::Claude => "claude",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "codex" => Some(Provider::Codex),
            "claude" => Some(Provider::Claude),
            _ => None,
        }
    }
}

/// The directories one host resolves for the enabled providers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Layout {
    /// `None` when Codex is not enabled or no home could be resolved.
    pub codex_home: Option<PathBuf>,
    /// `None` when Claude is not enabled or no home could be resolved.
    pub claude_home: Option<PathBuf>,
    /// `<host state>/transcripts`.
    pub host_dir: PathBuf,
}

impl Layout {
    /// The directory whose open files decide whether `provider`'s
    /// transcripts are in use.
    pub fn open_root(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Codex => self.codex_home.clone(),
            Provider::Claude => self.claude_projects(),
        }
    }
}

/// One transcript found on disk, with where its archive would go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Transcript {
    pub provider: Provider,
    pub path: PathBuf,
    pub agent_session_id: Option<String>,
    pub destination: PathBuf,
    pub bytes: u64,
    /// Milliseconds since the epoch; `None` when the clock value is unreadable.
    pub modified_ms: Option<i64>,
}

/// What one scan found.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    pub transcripts: Vec<Transcript>,
    /// Temporary files an interrupted run left in an archive directory.
    pub leftover_temps: Vec<PathBuf>,
    /// Entries that could not be read (counted, never guessed about).
    pub unreadable: u64,
    /// True when [`MAX_SCAN_ENTRIES`] stopped the walk early.
    pub truncated: bool,
    /// Directory entries listed, and the few of those whose name made them
    /// worth an `lstat`.
    pub entries_listed: u64,
    pub entries_stated: u64,
}

struct Walker<'a> {
    scan: &'a mut Scan,
    visited: u64,
}
