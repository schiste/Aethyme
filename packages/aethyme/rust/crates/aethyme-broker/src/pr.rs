//! Pull-request follow-up observation and routing.
//!
//! The broker owns the deterministic part: read PR state, classify the
//! marker in the PR body, detect new activity since the last broker run,
//! and prepare/dispatch a bounded agent prompt. The agent owns the
//! subjective part: deciding which comments require code changes and
//! making/replying to those changes.

use crate::broker::{AgentView, Broker, BrokerOpError};
use crate::error::BrokerError;
use crate::types::{NewPrWatchState, SessionStatus};
use serde_json::Value;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

mod activity;
mod check;
mod checks;
mod decision;
mod dispatch;
mod github;
mod prompt;
mod summary;
mod values;

use activity::activity_fingerprint;
use activity::activity_items;
pub use check::check_pr_followup;
#[cfg(test)]
use check::should_persist_cursor;
use checks::check_is_failing;
use checks::check_runs;
use decision::decision;
use decision::next_commands;
use dispatch::dispatch_to_agent;
use dispatch::write_prompt;
use github::load_pr;
use prompt::preview;
use prompt::render_agent_prompt;
use prompt::shell_word;
use summary::marker_from_body;
use summary::pr_summary;
use values::author_login;
use values::i64_value;
use values::path_string;
use values::str_value;

#[derive(Debug, thiserror::Error)]
pub enum PrError {
    #[error("failed to run gh {args}: {source}")]
    Spawn {
        args: String,
        source: std::io::Error,
    },

    #[error("gh {args} failed: {stderr}")]
    Gh { args: String, stderr: String },

    #[error("gh returned invalid json for {args}: {source}")]
    Json {
        args: String,
        source: serde_json::Error,
    },
}

#[derive(Debug, Clone)]
pub struct PrCheckOptions {
    pub target_branch: String,
    pub pr_number: Option<i64>,
    pub agent_name: String,
    pub dispatch: bool,
    pub agent_command: Option<String>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrMarker {
    ThumbsUp,
    Looking,
    None,
}

impl PrMarker {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ThumbsUp => "thumbs_up",
            Self::Looking => "looking",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrDecisionStatus {
    NoOpenPr,
    AllGoodMarker,
    NoNewActivity,
    NewActivityNoAction,
    NeedsAgent,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PrDecision {
    pub status: PrDecisionStatus,
    pub should_check_activity: bool,
    pub should_dispatch: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrDispatchStatus {
    NotRequested,
    NotNeeded,
    ExistingSessionPromptReady,
    SpawnedSession,
}

impl PrDispatchStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRequested => "not_requested",
            Self::NotNeeded => "not_needed",
            Self::ExistingSessionPromptReady => "existing_session_prompt_ready",
            Self::SpawnedSession => "spawned_session",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PrDispatchReport {
    pub status: PrDispatchStatus,
    pub session_id: Option<i64>,
    pub prompt_path: Option<String>,
    pub command: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PrSummary {
    pub number: i64,
    pub title: String,
    pub url: Option<String>,
    pub head_branch: String,
    pub head_oid: Option<String>,
    pub base_branch: String,
    pub is_draft: bool,
    pub review_decision: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PrActivityItem {
    pub kind: String,
    pub id: String,
    pub author: Option<String>,
    pub state: Option<String>,
    pub body_preview: Option<String>,
    pub url: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PrCheckRun {
    pub name: String,
    pub workflow: Option<String>,
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub details_url: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PrCheckReport {
    pub target_branch: String,
    pub head_branch: String,
    pub pr: Option<PrSummary>,
    pub marker: PrMarker,
    pub checked_activity: bool,
    pub previous_fingerprint: Option<String>,
    pub activity_fingerprint: Option<String>,
    pub new_activity: bool,
    pub comments: Vec<PrActivityItem>,
    pub reviews: Vec<PrActivityItem>,
    pub checks: Vec<PrCheckRun>,
    pub failing_checks: Vec<PrCheckRun>,
    pub decision: PrDecision,
    pub prompt_path: Option<String>,
    pub dispatch: PrDispatchReport,
    pub next_commands: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_marker_detection_supports_unicode_and_aliases() {
        assert_eq!(marker_from_body("ship it \u{1f44d}"), PrMarker::ThumbsUp);
        assert_eq!(marker_from_body("ship it :+1:"), PrMarker::ThumbsUp);
        assert_eq!(marker_from_body("watching :eyes:"), PrMarker::Looking);
        assert_eq!(marker_from_body("needs review"), PrMarker::None);
    }

    #[test]
    fn pr_activity_fingerprint_is_order_insensitive() {
        let a = PrActivityItem {
            kind: "comment".into(),
            id: "1".into(),
            author: Some("alice".into()),
            state: None,
            body_preview: Some("first".into()),
            url: None,
            updated_at: Some("2026-07-31T10:00:00Z".into()),
        };
        let b = PrActivityItem {
            kind: "review".into(),
            id: "2".into(),
            author: Some("bob".into()),
            state: Some("CHANGES_REQUESTED".into()),
            body_preview: None,
            url: None,
            updated_at: Some("2026-07-31T11:00:00Z".into()),
        };

        let first = activity_fingerprint(std::slice::from_ref(&a), std::slice::from_ref(&b), &[]);
        let reordered = activity_fingerprint(&[], &[b, a], &[]);
        assert_eq!(first, reordered);
    }

    #[test]
    fn pr_check_failure_detection_treats_failed_conclusions_as_actionable() {
        let failed = PrCheckRun {
            name: "ci".into(),
            workflow: None,
            status: Some("COMPLETED".into()),
            conclusion: Some("FAILURE".into()),
            details_url: None,
        };
        let skipped = PrCheckRun {
            name: "lint".into(),
            workflow: None,
            status: Some("COMPLETED".into()),
            conclusion: Some("SKIPPED".into()),
            details_url: None,
        };
        let pending = PrCheckRun {
            name: "deploy".into(),
            workflow: None,
            status: Some("IN_PROGRESS".into()),
            conclusion: None,
            details_url: None,
        };
        let status_context_failure = PrCheckRun {
            name: "legacy".into(),
            workflow: None,
            status: Some("FAILURE".into()),
            conclusion: None,
            details_url: None,
        };
        assert!(check_is_failing(&failed));
        assert!(!check_is_failing(&skipped));
        assert!(!check_is_failing(&pending));
        assert!(check_is_failing(&status_context_failure));
    }

    #[test]
    fn pr_cursor_waits_for_dispatch_when_actionable_activity_is_new() {
        assert!(!should_persist_cursor(true, false));
        assert!(should_persist_cursor(true, true));
        assert!(should_persist_cursor(false, false));
    }
}
