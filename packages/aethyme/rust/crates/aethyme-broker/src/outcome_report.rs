//! Outcome hooks (#1238, fourth primitive): one report from an automation
//! sets in motion what its `[[automation.outcomes]]` rule declares.
//!
//! ```toml
//! [[automation.outcomes]]
//! source = "prebuild:db-template"
//! issue = true                       # default true
//! labels = ["migrations"]            # must also be in [automation] issue_labels
//! notify_owners = true               # default false
//! paths = ["**/migrations/**"]       # narrow the owners
//! ```
//!
//! On a failure it resolves the owners of the reported commits, upserts the
//! outcome's issue (naming every owner's branch and pull request, live or
//! not), and sends each live owner an automation note linking the issue. On a
//! recovery it resolves the issue. Each action is recorded with its own
//! status: a refused or failed action is reported beside the others and never
//! hides the failure being reported. The rules are read, like the issue
//! policy, from the default branch's remote-tracking commit.

use crate::outcome_issues::{
    OutcomeIssueAction, OutcomeIssueRequest, OutcomeIssueResult, OutcomeRule,
};
use crate::{Broker, CommitOwner};
use serde::Serialize;

mod identity;
mod records;
mod report;
#[cfg(test)]
#[path = "outcome_report_tests.rs"]
mod tests;

pub use identity::outcome_fingerprint;
pub use identity::outcome_note_sender;
use records::cut;
use records::issue_record;
use records::owners_section;
use records::record;
pub use report::report_outcome;

pub const OUTCOME_REPORT_SCHEMA: &str = "aethyme.outcome-report/v1";

/// What an automation reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeReportRequest {
    pub source: String,
    /// `true` for a failure, `false` for a recovery.
    pub failed: bool,
    /// Distinguishes outcomes of one source, for example a template digest.
    pub key: Option<String>,
    /// The landed range the failure is about, for owner resolution.
    pub commits: Option<String>,
    /// Required with a failure.
    pub title: Option<String>,
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutcomeActionRecord {
    /// `owners`, `issue`, `note` or `resolve`.
    pub kind: &'static str,
    /// `done`, `deduplicated`, `skipped`, `refused` or `failed`.
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutcomeReport {
    pub schema: &'static str,
    pub source: String,
    /// `failed` or `recovered`.
    pub state: &'static str,
    pub fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<OutcomeIssueResult>,
    pub owners: Vec<CommitOwner>,
    pub actions: Vec<OutcomeActionRecord>,
}

#[derive(Debug, thiserror::Error)]
pub enum OutcomeReportError {
    #[error(
        "no [[automation.outcomes]] rule for source {0:?} on the default branch; declare one in .aethyme/config.toml"
    )]
    NoRule(String),
    #[error("{0}")]
    InvalidRequest(String),
}

/// The issue step, so the flow can be exercised without GitHub.
pub trait OutcomeIssueSink {
    fn upsert(
        &mut self,
        broker: &mut Broker,
        request: &OutcomeIssueRequest,
    ) -> Result<OutcomeIssueResult, String>;
}

/// The real issue step: the trusted policy and journal of `repo`, writing
/// through the coordinated layer when a session is given.
pub struct RepositoryIssueSink<'a> {
    pub repo: &'a crate::GitRepo,
    pub session: Option<i64>,
}

impl OutcomeIssueSink for RepositoryIssueSink<'_> {
    fn upsert(
        &mut self,
        broker: &mut Broker,
        request: &OutcomeIssueRequest,
    ) -> Result<OutcomeIssueResult, String> {
        let coordinated = self.session.map(|session| (broker, session));
        crate::upsert_outcome_issue_for_repository(self.repo, request, coordinated)
            .map_err(|error| format!("{}: {error}", error.code()))
    }
}
