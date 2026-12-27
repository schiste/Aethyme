//! First-run safety for archiving that is on by default.
//!
//! A host that never wrote `archive = true|false` archives by default, and
//! archiving moves the owner's files. So before the background worker's first
//! automatic pass on such a host, `aethyme broker status` shows one notice
//! (`transcripts.archiving-default-on`: what is archived, after how many
//! inactive days, how to change the days or turn it off), and the worker
//! archives nothing until 24 hours after that notice was first shown. The time
//! is recorded in `<host state>/transcripts/first-run.json`. An explicit
//! setting (`aethyme transcripts enable`) or a manual
//! `aethyme transcripts archive --apply` skips the wait.

use super::config::{EnabledSource, TranscriptsConfig};
use super::providers::Provider;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

mod advice;
mod notice;
mod report;
mod state;

pub(crate) use advice::default_on_advice;
pub(crate) use advice::start_lines;
pub(crate) use notice::notice_advice_at;
use notice::notice_summary;
use notice::scope;
use report::instant;
pub(crate) use report::status;
pub(crate) use report::status_lines;
pub(crate) use state::acknowledge;
pub(crate) use state::read;
pub(crate) use state::record_notice;

/// The first-run state file, under `<host state>/transcripts/`.
pub(crate) const STATE_FILE: &str = "first-run.json";

/// How long after the notice is first shown the worker waits.
pub(crate) const NOTICE_WAIT_MS: i64 = 24 * 60 * 60 * 1000;

/// The advice id `broker status` shows during the wait.
pub(crate) const ADVICE_ID: &str = "transcripts.archiving-default-on";

/// What the host recorded about the default-on notice.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstRunState {
    /// When `broker status` first showed the notice.
    #[serde(default)]
    pub noticed_at_ms: Option<i64>,
    /// When the owner archived by hand, which skips the wait for good.
    #[serde(default)]
    pub acknowledged_at_ms: Option<i64>,
    /// What acknowledged it (`archive_apply`).
    #[serde(default)]
    pub acknowledged_by: Option<String>,
}

/// Whether the background worker may archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    /// Explicitly enabled, acknowledged, or the wait is over.
    Open,
    /// On by default and the notice has not been shown yet.
    NoticePending,
    /// On by default and the notice was shown less than 24 hours ago.
    Waiting,
}

impl Gate {
    pub fn label(self) -> &'static str {
        match self {
            Gate::Open => "open",
            Gate::NoticePending => "notice_pending",
            Gate::Waiting => "waiting",
        }
    }
}

/// Whether the background worker may archive at `now_ms`.
pub(crate) fn gate(config: &TranscriptsConfig, state: &FirstRunState, now_ms: i64) -> Gate {
    if config.enabled_source == EnabledSource::Settings || state.acknowledged_at_ms.is_some() {
        return Gate::Open;
    }
    match state.noticed_at_ms {
        None => Gate::NoticePending,
        Some(noticed) if now_ms < noticed.saturating_add(NOTICE_WAIT_MS) => Gate::Waiting,
        Some(_) => Gate::Open,
    }
}

/// The first-run part of `transcripts status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FirstRunStatus {
    pub gate: Gate,
    #[serde(flatten)]
    pub state: FirstRunState,
    /// When automatic archiving may start, once the notice was shown.
    pub automatic_archiving_from_ms: Option<i64>,
    /// The same instant as RFC 3339 UTC.
    pub automatic_archiving_from: Option<String>,
    /// The one-line notice while the worker waits (`None` once open).
    pub notice: Option<String>,
    /// How to change the days or turn archiving off (empty once open).
    pub commands: Vec<String>,
}

/// The commands every surface of the notice names.
fn notice_commands() -> Vec<String> {
    vec![
        "aethyme transcripts status".into(),
        "aethyme transcripts enable --after-inactive-days <n>".into(),
        "aethyme transcripts disable".into(),
    ]
}
