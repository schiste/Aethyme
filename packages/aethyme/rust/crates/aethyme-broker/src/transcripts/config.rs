//! `[transcripts]` in `<host state>/transcripts/settings.toml`. Archiving is
//! on by default (Codex and Claude Code) when the file is absent or omits
//! `archive`; an explicit `archive = false` turns it off.
//! `aethyme transcripts enable|disable` writes this file and nothing else.

use super::providers::Provider;
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod parse;
mod values;
mod write;

use values::absolute_path;
use values::days;
use values::positive_integer;
pub(crate) use write::write_settings;

/// The settings file, under `<host state>/transcripts/`.
pub const SETTINGS_FILE: &str = "settings.toml";

/// Days without activity before a Codex transcript qualifies.
pub const DEFAULT_ARCHIVE_AFTER_INACTIVE_DAYS: u32 = 3;

/// Claude Code keeps no transcript open while a session is idle, so its
/// transcripts wait longer before they count as finished.
pub const DEFAULT_ARCHIVE_AFTER_INACTIVE_DAYS_CLAUDE: u32 = 14;

const MAX_ARCHIVE_AFTER_DAYS: i64 = 3650;

const MIB: u64 = 1024 * 1024;

const GIB: u64 = 1024 * MIB;

/// Unattended archiving reads at most this many source bytes per second.
pub const DEFAULT_BYTES_PER_SECOND: u64 = 32 * MIB;

/// A configured rate is never slower than this, so the lane always progresses.
pub const MIN_BYTES_PER_SECOND: u64 = 4 * MIB;

/// Below this much free space on the archive volume the lane runs unpaced:
/// the space is needed now.
pub const DEFAULT_FREE_SPACE_FLOOR_BYTES: u64 = 20 * GIB;

/// Where `archive` came from: the built-in default (no settings file, or a
/// file that omits `archive`) or an explicit `archive = true|false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnabledSource {
    Default,
    Settings,
}

impl EnabledSource {
    pub fn label(self) -> &'static str {
        match self {
            EnabledSource::Default => "default",
            EnabledSource::Settings => "settings",
        }
    }
}

/// The host's transcript-archiving settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TranscriptsConfig {
    pub archive: bool,
    /// Whether `archive` is the default or set in the settings file.
    pub enabled_source: EnabledSource,
    /// Days without activity before a Codex transcript qualifies
    /// (`archive_after_inactive_days`; the older `archive_after_days` is
    /// still read).
    pub archive_after_inactive_days: u32,
    /// Days without activity before a Claude Code transcript qualifies
    /// (`archive_after_inactive_days_claude`; the older
    /// `archive_after_days_claude` is still read).
    pub archive_after_inactive_days_claude: u32,
    pub providers: Vec<Provider>,
    /// Overrides `$CODEX_HOME` and `~/.codex`.
    pub codex_home: Option<PathBuf>,
    /// Overrides `$CLAUDE_CONFIG_DIR` and `~/.claude`.
    pub claude_home: Option<PathBuf>,
    /// Repositories whose broker databases link sessions to transcripts, in
    /// addition to the ones found in the worktree registry and transcripts.
    pub repositories: Vec<PathBuf>,
    pub bytes_per_second: u64,
    pub free_space_floor_bytes: u64,
}

impl Default for TranscriptsConfig {
    fn default() -> Self {
        Self {
            archive: true,
            enabled_source: EnabledSource::Default,
            archive_after_inactive_days: DEFAULT_ARCHIVE_AFTER_INACTIVE_DAYS,
            archive_after_inactive_days_claude: DEFAULT_ARCHIVE_AFTER_INACTIVE_DAYS_CLAUDE,
            providers: vec![Provider::Codex, Provider::Claude],
            codex_home: None,
            claude_home: None,
            repositories: Vec::new(),
            bytes_per_second: DEFAULT_BYTES_PER_SECOND,
            free_space_floor_bytes: DEFAULT_FREE_SPACE_FLOOR_BYTES,
        }
    }
}

impl TranscriptsConfig {
    /// Days without activity before `provider`'s transcripts qualify.
    pub fn days_for(&self, provider: Provider) -> u32 {
        match provider {
            Provider::Codex => self.archive_after_inactive_days,
            Provider::Claude => self.archive_after_inactive_days_claude,
        }
    }

    /// The pacing rate, never below [`MIN_BYTES_PER_SECOND`].
    pub fn effective_bytes_per_second(&self) -> u64 {
        self.bytes_per_second.max(MIN_BYTES_PER_SECOND)
    }
}

/// What `enable` or `disable` changes.
#[derive(Debug, Clone, Default)]
pub(crate) struct SettingsChange {
    pub archive: bool,
    /// Written as `archive_after_inactive_days` (the older
    /// `archive_after_days` key is then removed so one value remains).
    pub archive_after_inactive_days: Option<u32>,
    pub providers: Option<Vec<Provider>>,
}
