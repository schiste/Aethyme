//! Automation outcome issues keyed by fingerprint (#1238, first primitive).
//!
//! Work nobody watches -- a prebuild, a budget that keeps being missed --
//! needs somewhere durable to say "this is failing". `broker advanced issues
//! upsert` gives an automation one issue per fingerprint:
//!
//! - the first failure opens an issue whose body carries a hidden marker,
//!   `<!-- aethyme-outcome:<fingerprint> -->`;
//! - a repeat while it is open adds one bounded comment, at most once per
//!   `issue_comment_interval_minutes`;
//! - `--resolve` comments and closes the open issue, and does nothing when
//!   none is open.
//!
//! **Policy.** Nothing is written unless the repository opts in on its
//! default branch:
//!
//! ```toml
//! [automation]
//! issues = "allow"                 # default "deny"
//! issue_labels = ["ci:local"]      # the only labels an upsert may set
//! issues_per_day = 10              # opens + comments per UTC day
//! issue_comment_interval_minutes = 360
//! ```
//!
//! A denied, unlabelled or over-budget request writes nothing to GitHub; the
//! refusal is recorded locally and returned as a structured outcome.
//!
//! **Journal.** Every write is preceded by a durable pending entry in
//! `.aethyme/run/automation-issues.json`, taken under an exclusive lock. An
//! interrupted create is never retried blindly: the next upsert looks for the
//! marker first and adopts the issue it finds. Writes made with a session go
//! through the coordinated GitHub operation layer as well, which journals and
//! blocks on an ambiguous outcome; without a session the broker runs `gh`
//! itself, under this journal and the repository policy.

use crate::text_redaction::redact_secrets;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod comments;
mod journal;
mod lookup;
mod policy;
mod policy_defaults;
mod quota;
mod repository;
mod system_gh;
#[cfg(test)]
#[path = "outcome_issues_tests.rs"]
mod tests;
mod text;
mod upsert;
mod validation;

use comments::repeat_comment;
use comments::resolve_comment;
use comments::utc_day;
use lookup::find_open;
use lookup::gh_read;
pub use lookup::issue_number_from_url;
use lookup::parse_issue;
pub use policy_defaults::outcome_marker;
use policy_defaults::outcome_rules;
pub use policy_defaults::valid_outcome_source;
use quota::result;
pub use repository::recent_outcome_issue_refusals;
pub use repository::upsert_outcome_issue_for_repository;
use text::clean;
pub use text::issue_body;
pub use text::issue_title;
pub use upsert::upsert_outcome_issue;
use validation::valid_fingerprint;
use validation::valid_repository;

/// The configuration table that holds the policy, as printed in refusals.
pub const AUTOMATION_ISSUES_POLICY_KEY: &str = "automation.issues";

pub const OUTCOME_ISSUE_SCHEMA: &str = "aethyme.outcome-issue/v1";

const STATE_FILE: &str = "automation-issues.json";

const LOCK_FILE: &str = "automation-issues.lock";

const STATE_SCHEMA: u32 = 1;

pub const DEFAULT_ISSUES_PER_DAY: u32 = 10;

pub const DEFAULT_COMMENT_INTERVAL_MINUTES: u64 = 360;

pub const TITLE_MAX_CHARS: usize = 200;

pub const BODY_MAX_BYTES: usize = 16 * 1024;

pub const COMMENT_MAX_BYTES: usize = 4 * 1024;

pub const FINGERPRINT_MAX_CHARS: usize = 128;

/// How long an interrupted create waits for search to show its issue before
/// the journal gives up on it and allows a new one.
pub const PENDING_CREATE_GRACE_MS: i64 = 15 * 60 * 1000;

/// Local refusals kept for `doctor`-style inspection.
const REFUSALS_KEPT: usize = 20;

/// `[automation]` on the default branch. Absent or unreadable denies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomationIssuesPolicy {
    pub allow: bool,
    pub labels: Vec<String>,
    pub per_day: u32,
    pub comment_interval_minutes: u64,
    /// `[[automation.outcomes]]` rules (#1238).
    pub outcomes: Vec<OutcomeRule>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AutomationTable {
    issues: Option<String>,
    #[serde(default)]
    issue_labels: Vec<String>,
    issues_per_day: Option<u32>,
    issue_comment_interval_minutes: Option<u64>,
    #[serde(default)]
    outcomes: Vec<OutcomeRuleTable>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutcomeRuleTable {
    source: String,
    issue: Option<bool>,
    #[serde(default)]
    labels: Vec<String>,
    notify_owners: Option<bool>,
    #[serde(default)]
    paths: Vec<String>,
}

/// One `[[automation.outcomes]]` rule (#1238): what an automation's failure
/// and recovery set in motion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutcomeRule {
    /// `<kind>:<name>`, for example `prebuild:db-template`.
    pub source: String,
    /// Keep one issue for the outcome (default `true`).
    pub issue: bool,
    pub labels: Vec<String>,
    /// Send a note to the live sessions behind the reported commits
    /// (default `false`).
    pub notify_owners: bool,
    /// Narrow the owners to commits touching these globs.
    pub paths: Vec<String>,
}

/// One upsert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeIssueRequest {
    /// `owner/name`.
    pub repository: String,
    pub fingerprint: String,
    pub title: String,
    /// Markdown; redacted and bounded before it is written. Optional only
    /// with `resolve`.
    pub body: Option<String>,
    pub labels: Vec<String>,
    pub resolve: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeIssueAction {
    Created,
    Commented,
    RateLimited,
    Resolved,
    NothingToResolve,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutcomeIssueResult {
    pub schema: &'static str,
    pub repository: String,
    pub fingerprint: String,
    pub action: OutcomeIssueAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_url: Option<String>,
    /// Set with `refused`: `automation_issues_denied`, `label_not_allowed`,
    /// `daily_budget_exhausted` or `reconciliation_pending`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    pub message: String,
    /// Coordinated operation ids of the writes, when made with a session.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub operation_ids: Vec<i64>,
}

#[derive(Debug, thiserror::Error)]
pub enum OutcomeIssueError {
    #[error("invalid fingerprint {0:?}: use 1-128 of A-Z a-z 0-9 . _ : / -")]
    InvalidFingerprint(String),
    #[error("invalid repository {0:?}: expected owner/name")]
    InvalidRepository(String),
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    Policy(String),
    #[error("GitHub: {0}")]
    Gh(String),
    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// An issue as GitHub reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueRef {
    pub number: u64,
    pub url: String,
    pub open: bool,
    pub body: String,
}

/// The GitHub calls an upsert needs. Reads may run directly; writes return
/// the coordinated operation id when one journaled them.
pub trait OutcomeIssueGh {
    /// One issue by number, `None` when it does not exist.
    fn view(&mut self, repository: &str, number: u64) -> Result<Option<IssueRef>, String>;
    /// Open issues whose body may contain `marker` (search is fuzzy; the
    /// caller checks the exact marker).
    fn search_open(&mut self, repository: &str, marker: &str) -> Result<Vec<IssueRef>, String>;
    fn create(
        &mut self,
        repository: &str,
        title: &str,
        body: &str,
        labels: &[String],
    ) -> Result<(IssueRef, Option<i64>), String>;
    fn comment(&mut self, repository: &str, number: u64, body: &str)
    -> Result<Option<i64>, String>;
    fn close(&mut self, repository: &str, number: u64) -> Result<Option<i64>, String>;
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
struct State {
    schema: u32,
    #[serde(default)]
    fingerprints: BTreeMap<String, FingerprintState>,
    /// Opens and comments per UTC day (`YYYY-MM-DD`); only today is kept.
    #[serde(default)]
    daily: BTreeMap<String, u32>,
    #[serde(default)]
    refusals: Vec<Refusal>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
struct FingerprintState {
    repository: String,
    issue_number: Option<u64>,
    issue_url: Option<String>,
    last_comment_ms: Option<i64>,
    /// A write that started and has not been confirmed.
    pending: Option<Pending>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Pending {
    action: String,
    at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Refusal {
    at_ms: i64,
    repository: String,
    fingerprint: String,
    code: String,
}

struct Journal {
    path: PathBuf,
    state: State,
}

/// Reads through `gh` directly; writes through `gh` directly (sessionless)
/// or through the coordinated operation layer when a session is given.
pub struct SystemGh<'a> {
    pub coordinated: Option<(&'a mut crate::Broker, i64)>,
}

impl OutcomeIssueGh for SystemGh<'_> {
    fn view(&mut self, repository: &str, number: u64) -> Result<Option<IssueRef>, String> {
        let number_text = number.to_string();
        match gh_read(&[
            "issue",
            "view",
            &number_text,
            "--repo",
            repository,
            "--json",
            "number,url,state,body",
        ]) {
            Ok(stdout) => {
                let value: serde_json::Value =
                    serde_json::from_str(&stdout).map_err(|e| e.to_string())?;
                Ok(parse_issue(&value).filter(|issue| issue.number == number))
            }
            Err(error) if error.contains("Could not resolve") || error.contains("not found") => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn search_open(&mut self, repository: &str, marker: &str) -> Result<Vec<IssueRef>, String> {
        let needle = marker.trim_start_matches("<!-- ").trim_end_matches(" -->");
        let query = format!("\"{needle}\" in:body");
        let stdout = gh_read(&[
            "issue",
            "list",
            "--repo",
            repository,
            "--state",
            "open",
            "--search",
            &query,
            "--json",
            "number,url,state,body",
            "--limit",
            "20",
        ])?;
        let values: Vec<serde_json::Value> =
            serde_json::from_str(&stdout).map_err(|e| e.to_string())?;
        Ok(values.iter().filter_map(parse_issue).collect())
    }

    fn create(
        &mut self,
        repository: &str,
        title: &str,
        body: &str,
        labels: &[String],
    ) -> Result<(IssueRef, Option<i64>), String> {
        let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut file, body.as_bytes()).map_err(|e| e.to_string())?;
        let mut args: Vec<String> = [
            "issue",
            "create",
            "--repo",
            repository,
            "--title",
            title,
            "--body-file",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        args.push(file.path().to_string_lossy().into_owned());
        for label in labels {
            args.push("--label".into());
            args.push(label.clone());
        }
        let (stdout, operation) = self.write(
            "issues/outcome/create".into(),
            "automation outcome issue authorized by [automation] issues = \"allow\"".into(),
            args,
        )?;
        let (number, url) = issue_number_from_url(&stdout)
            .ok_or_else(|| format!("gh issue create printed no issue URL: {}", stdout.trim()))?;
        Ok((
            IssueRef {
                number,
                url,
                open: true,
                body: body.to_string(),
            },
            operation,
        ))
    }

    fn comment(
        &mut self,
        repository: &str,
        number: u64,
        body: &str,
    ) -> Result<Option<i64>, String> {
        let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut file, body.as_bytes()).map_err(|e| e.to_string())?;
        let args = vec![
            "issue".into(),
            "comment".into(),
            number.to_string(),
            "--repo".into(),
            repository.into(),
            "--body-file".into(),
            file.path().to_string_lossy().into_owned(),
        ];
        self.write(
            format!("issues/{number}/outcome/comment"),
            "automation outcome issue authorized by [automation] issues = \"allow\"".into(),
            args,
        )
        .map(|(_, operation)| operation)
    }

    fn close(&mut self, repository: &str, number: u64) -> Result<Option<i64>, String> {
        let args = vec![
            "issue".into(),
            "close".into(),
            number.to_string(),
            "--repo".into(),
            repository.into(),
            "--reason".into(),
            "completed".into(),
        ];
        self.write(
            format!("issues/{number}/outcome/close"),
            "automation outcome recovered; [automation] issues = \"allow\"".into(),
            args,
        )
        .map(|(_, operation)| operation)
    }
}

/// A refusal kept in the local journal, newest last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutcomeIssueRefusal {
    pub at_ms: i64,
    pub repository: String,
    pub fingerprint: String,
    pub code: String,
}
