//! Prebuild (#1237, E12): build a component's template for the tip of a ref
//! before anyone asks, in a quiet window, from the previous template.
//!
//! ```toml
//! [[prebuild]]
//! name = "db-template"
//! profile = "backend"
//! component = "db"                   # declares template / template_inputs
//! ref = "default_branch"             # or integration, or any local ref
//! derive_from_previous = true        # AETHYME_PREBUILD_PREVIOUS_ID/_DIGEST
//! when = ["host_idle", "outside:09:00-19:00"]   # any of; empty = always
//! keep = 2
//! ```
//!
//! The entries are read from the default branch's environments file, so a
//! worktree cannot declare what the host builds. For each, the tip of `ref`
//! is checked out in a host-owned clone that shares the repository's
//! objects (`git clone --shared`; nothing is registered in the repository),
//! the component is compiled from the file at that commit, and its template
//! digest is computed exactly as `env up` computes it. When the digest
//! already has a template, nothing runs. Otherwise the template is built
//! under the digest's own exclusive key once a condition in `when` holds,
//! so a concurrent `env up` of the same digest waits for it instead of
//! building it twice. A failed build leaves the previous template published
//! and is not retried until the digest changes (or `env prebuild --run`).
//!
//! Each failure and the recovery after it are reported through
//! `[[automation.outcomes]] source = "prebuild:<name>"` when the default
//! branch declares it (one issue per prebuild; the owners of the commits
//! since the last good build). Every run is recorded on the prebuild's
//! state and as the `prebuild.<name>` timing that `env budgets` reads.
//!
//! The template hook runs without an environment: it gets the component's
//! `env` and `pass_env`, `AETHYME_ENV_TEMPLATE_ID` and the
//! `AETHYME_PREBUILD_*` variables, but no environment ports or namespace.
//! A digest that reads `pass_env` or `cache_env` values only matches what
//! `env up` computes when the supervisor sees the same values.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod approval;
mod checkout;
mod conditions;
mod decision;
mod gates;
mod recovery;
mod registration;
mod reporting;
mod repository_run;
mod run;
mod state;
mod supervision;

use approval::unapproved;
pub use checkout::checkout_at;
use checkout::home;
pub use decision::{artifact_of, decide, local_minutes};
pub use gates::{gate, host_memory_used_pct, memory_gate};
pub use recovery::any_pending;
use recovery::recover;
pub use registration::nudge_after_fetch;
pub use repository_run::run_for_repository;
use run::run_one;
use state::{cut, host_last_activity, load_states, short};
pub use supervision::{host_file, supervised_roots};

pub const PREBUILD_SCHEMA: &str = "aethyme.env-prebuild/v1";

/// How often the supervisor looks at prebuilds.
pub const SUPERVISOR_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Runs kept on each prebuild's state.
pub const RUNS_KEPT: usize = 20;

/// The host directory prebuild checkouts and logs live in.
pub const PREBUILD_DIRECTORY: &str = "prebuild";

/// One `when` condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    /// No environment on the host was active for `quiet_minutes`.
    HostIdle,
    /// Local time in `[start, end)` minutes after midnight (wrapping).
    Inside(u16, u16),
    Outside(u16, u16),
}

/// What the gate looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateInputs {
    /// Local time, minutes after midnight.
    pub local_minutes: u16,
    /// The newest client activity of any environment on the host.
    pub last_activity_ms: Option<i64>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Never looked at.
    #[default]
    New,
    /// The tip's template is published.
    Ready,
    /// The tip's template is missing and the gate is closed.
    Waiting,
    /// The tip's template failed to build; held until the digest changes.
    Failed,
}

/// One build.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrebuildRun {
    pub commit: String,
    pub digest: String,
    pub template_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub derived_from: Option<String>,
    pub started_at: i64,
    pub seconds: f64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What a prebuild left behind, kept as JSON in the environment store.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PrebuildState {
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The tip last looked at, and its template digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The last tip whose template was published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok_commit: Option<String>,
    /// The digest whose build failed: not retried while it stays the tip's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_digest: Option<String>,
    /// A failure was reported and its recovery not yet.
    #[serde(default)]
    pub failure_reported: bool,
    #[serde(default)]
    pub runs: Vec<PrebuildRun>,
}

/// What to do about one tip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// The tip's template exists: nothing to build.
    Published,
    /// This digest already failed; held until the digest changes.
    Held,
    Wait(String),
    Build,
}

/// One prebuild's result for a report.
#[derive(Debug, Clone, Serialize)]
pub struct PrebuildReport {
    pub name: String,
    pub reference: String,
    /// `unchanged`, `published`, `held`, `waiting`, `built`, `failed` or
    /// `error`.
    pub result: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<PrebuildRun>,
    /// Older templates evicted after a build.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pruned: Vec<PathBuf>,
    /// What the outcome hook did, when a failure or recovery was reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<serde_json::Value>,
}

/// Report a failure or recovery through the outcome hook, opening the
/// broker only now. Without a declared rule nothing is written and the
/// report says so.
pub trait OutcomeReporter {
    fn report(&mut self, request: &crate::OutcomeReportRequest) -> serde_json::Value;
}

/// The real reporter: `main_root`'s trusted rules, broker and issue journal.
pub struct RepositoryReporter<'a> {
    pub main_root: &'a Path,
}
