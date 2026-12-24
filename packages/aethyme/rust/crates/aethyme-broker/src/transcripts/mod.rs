//! `aethyme transcripts`: archiving of closed agent transcripts, on by
//! default.
//!
//! Agent transcripts grow without bound (tens of GiB on a busy host) and are
//! almost never read once their session is over. Unless the owner turned it
//! off (`[transcripts] archive = false` in
//! `<host state>/transcripts/settings.toml`, written by
//! `aethyme transcripts disable`), a transcript that has been inactive for
//! more than `archive_after_inactive_days` (its newest modification time,
//! last record timestamp, and linked broker session activity are all that
//! old), open in no process, and whose linked broker sessions are all closed
//! with their checkouts gone, is compressed with zstd and moved: Codex
//! transcripts into Codex's own `archived_sessions/` as `.jsonl.zst` (which
//! Codex unarchives and resumes natively), Claude Code transcripts under
//! Aethyme's host state (restored with `aethyme transcripts restore`).
//! Nothing runs, and no directory is listed, while the setting is off.
//!
//! On a host that never set `archive` explicitly, the background worker
//! waits 24 hours after `aethyme broker status` first shows the
//! `transcripts.archiving-default-on` notice (`first_run.rs`).
//!
//! The lane runs from the existing detached background worker at low
//! priority and a bounded byte rate, or on demand with
//! `aethyme transcripts archive --apply`. It never touches broker databases
//! except to read them, and keeps its own small index beside its settings.

pub use archive::Restored;
pub use config::{EnabledSource, SETTINGS_FILE, TranscriptsConfig};
pub use eligibility::SkipReason;
pub use first_run::{FirstRunState, FirstRunStatus, Gate};
#[cfg(test)]
pub(crate) use first_run::{
    notice_advice_at as default_on_advice_at, start_lines as default_on_start_lines,
};
pub use index::ArchiveRow;
pub(crate) use linkage::note_holder_bound;
pub use providers::Provider;
pub(crate) use run::run_worker_lane;
pub use run::{RunReport, StatusReport};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod agents;
mod archive;
mod archive_root;
pub mod cli;
mod config;
mod eligibility;
mod environment;
mod first_run;
mod index;
mod lane_lock;
mod linkage;
mod notices;
mod open_files;
mod pacing;
mod private_files;
mod providers;
mod run;
mod safe_fs;
#[cfg(test)]
mod tests;

pub(crate) use environment::host_settings;
pub(crate) use notices::start_notice_lines;
pub(crate) use notices::status_advice;
pub(crate) use private_files::best_effort;
pub(crate) use private_files::ensure_private_directory;
pub(crate) use private_files::ensure_private_file;
pub(crate) use private_files::sync_directory;

/// Directory under the host state directory that holds everything here.
pub const HOST_DIRECTORY: &str = "transcripts";

/// Where this host keeps its agent homes and Aethyme state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Environment {
    /// `<host state>/transcripts`.
    pub host_dir: PathBuf,
    pub home: Option<PathBuf>,
    /// `$CODEX_HOME`.
    pub codex_home: Option<PathBuf>,
    /// `$CLAUDE_CONFIG_DIR`.
    pub claude_home: Option<PathBuf>,
    /// Whether the host's worktree registry is consulted for repositories.
    pub use_registry: bool,
    /// Free bytes to assume on every archive volume (tests); `None` reads
    /// the volume.
    pub free_space_override: Option<u64>,
}

static HOST_SETTINGS: std::sync::OnceLock<Option<(Environment, TranscriptsConfig)>> =
    std::sync::OnceLock::new();

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// The lane's single-flight lock: an advisory lock on
/// `<host state>/transcripts/archive.lock`, which the kernel releases when
/// its holder exits however it exits, so a crashed run never wedges the
/// next. The holder's pid and start time are written into the file for
/// diagnosis.
pub(crate) struct LaneLock {
    _lock: crate::file_lock::ExclusiveFileLock,
}

pub(crate) const LOCK_FILE: &str = "archive.lock";
