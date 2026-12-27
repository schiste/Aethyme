//! Durable, provider-neutral pull-request observation.
//!
//! Providers return metadata only. Comment and review bodies remain at the
//! provider and must be retrieved explicitly by the receiving agent.

use crate::{Broker, BrokerOpError, resolve_github_target};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::process::Command;

mod activity_names;
mod batch_names;
mod batches;
mod input;
mod poll;
mod provider;
mod snapshot;
mod tick;
mod timestamps;
mod watches;

use input::normalize_event_kinds;
use input::validate_watch_input;
use poll::scheduler_failure;
pub(crate) use provider::activity_digest;
use snapshot::parse_github_snapshot;
pub(crate) use timestamps::parse_iso8601_utc_ms;

pub const PULL_REQUEST_WATCH_SCHEMA_VERSION: u32 = 1;

pub const PULL_REQUEST_SCHEDULER_SCHEMA_VERSION: u32 = 1;

pub const DEFAULT_PR_WATCH_INTERVAL_SECONDS: u64 = 60;

pub const DEFAULT_PR_SCHEDULER_LIMIT: usize = 32;

pub const MAX_PR_SCHEDULER_LIMIT: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestActivityKind {
    Comment,
    Review,
    Check,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestWatchStatus {
    Active,
    Paused,
    Completed,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestActivityMetadata {
    pub kind: PullRequestActivityKind,
    pub provider_id: String,
    pub author: Option<String>,
    pub state: Option<String>,
    pub url: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestActivity {
    pub id: i64,
    pub watch_id: i64,
    #[serde(flatten)]
    pub metadata: PullRequestActivityMetadata,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestBatchStatus {
    Pending,
    Acknowledged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestBatchAckOutcome {
    Addressed,
    Stale,
    NonActionable,
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestActivityBatch {
    pub id: i64,
    pub watch_id: i64,
    pub head_sha: String,
    pub digest: String,
    pub activities: Vec<PullRequestActivity>,
    pub status: PullRequestBatchStatus,
    pub ack_outcome: Option<PullRequestBatchAckOutcome>,
    pub ack_reason_digest: Option<String>,
    pub created_at: i64,
    pub acknowledged_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestSnapshot {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub target_branch: String,
    pub head_branch: String,
    pub head_sha: String,
    pub is_draft: bool,
    /// When the provider says the pull request was created, in Unix
    /// milliseconds.
    ///
    /// The only trustworthy source for how long a pull request existed:
    /// `created_at` on a watch row is when *Aethyme* started watching, which is
    /// always after the pull request opened, and `observed_at` on an
    /// observation row is a record of one poll. A pull request that opened and
    /// closed between two watches has no local record of ever existing.
    pub created_at_ms: Option<i64>,
    /// When the provider says it was merged, in Unix milliseconds.
    ///
    /// Written once, from the first poll that sees `mergedAt`; a later poll
    /// reports the same instant, so this does not drift.
    pub merged_at_ms: Option<i64>,
    pub activities: Vec<PullRequestActivityMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestWatchRequest {
    pub repository: String,
    pub pr_number: i64,
    pub event_kinds: Vec<PullRequestActivityKind>,
}

pub trait PullRequestWatchProvider {
    fn inspect(
        &self,
        request: &PullRequestWatchRequest,
    ) -> Result<PullRequestSnapshot, PullRequestWatchError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct GithubCliPullRequestWatchProvider;

#[derive(Debug, thiserror::Error)]
pub enum PullRequestWatchError {
    #[error("watch tick provider budget exhausted; observation deferred")]
    TickBudgetExhausted,
    #[error("invalid pull request watch: {0}")]
    Invalid(String),
    #[error("pull request watch {0} was not found")]
    NotFound(i64),
    #[error("pull request watch provider failed to start: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("pull request watch provider failed: {0}")]
    Provider(String),
    #[error("pull request watch provider returned invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct NewPullRequestWatch {
    pub session_id: i64,
    pub provider: String,
    pub canonical_repository: String,
    pub display_repository: String,
    pub pr_number: i64,
    pub target_branch: String,
    pub head_sha: String,
    pub is_draft: bool,
    pub event_kinds: Vec<PullRequestActivityKind>,
    pub poll_interval_seconds: u64,
    pub cursor_digest: String,
    pub baseline_activities: Vec<PullRequestActivityMetadata>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestWatch {
    pub schema_version: u32,
    pub id: i64,
    pub session_id: i64,
    pub provider: String,
    pub canonical_repository: String,
    pub display_repository: String,
    pub pr_number: i64,
    pub target_branch: String,
    pub head_sha: String,
    pub is_draft: bool,
    pub status: PullRequestWatchStatus,
    pub event_kinds: Vec<PullRequestActivityKind>,
    pub poll_interval_seconds: u64,
    pub cursor_digest: String,
    pub last_polled_at: Option<i64>,
    pub next_poll_at: Option<i64>,
    pub last_error_code: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestWatchPollReport {
    pub watch: PullRequestWatch,
    pub changed: bool,
    pub activity_count: usize,
    pub new_activity_count: usize,
    pub batch: Option<PullRequestActivityBatch>,
    pub previous_cursor_digest: String,
    pub observed_cursor_digest: String,
    pub pr_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestSchedulerDisposition {
    Polled,
    Failed,
    DeferredByRateLimit,
    DeferredByBudget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestSchedulerWatchResult {
    pub watch_id: i64,
    pub canonical_repository: String,
    pub pr_number: i64,
    pub due_at: i64,
    pub attempted: bool,
    pub disposition: PullRequestSchedulerDisposition,
    pub error_code: Option<String>,
    pub retry_at: Option<i64>,
    pub poll: Option<PullRequestWatchPollReport>,
}

/// Stable, adapter-neutral result of one explicit foreground scheduling tick.
///
/// A host scheduler decides when to invoke a tick. The broker performs no
/// background network activity and returns enough state for launchd, systemd,
/// Chau7, or another supervisor to schedule the next invocation safely.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestSchedulerTickReport {
    pub schema_version: u32,
    pub tick_at: i64,
    pub limit: usize,
    pub due_watch_count: usize,
    pub attempted_watch_count: usize,
    pub successful_watch_count: usize,
    pub failed_watch_count: usize,
    pub deferred_watch_count: usize,
    pub rate_limit_until: Option<i64>,
    pub next_tick_at: Option<i64>,
    pub results: Vec<PullRequestSchedulerWatchResult>,
}

pub(crate) struct PullRequestWatchPollStorageResult {
    pub watch: PullRequestWatch,
    pub batch: Option<PullRequestActivityBatch>,
}

impl PullRequestWatchProvider for GithubCliPullRequestWatchProvider {
    fn inspect(
        &self,
        request: &PullRequestWatchRequest,
    ) -> Result<PullRequestSnapshot, PullRequestWatchError> {
        Self::inspect_with_deadline(request, std::time::Duration::from_secs(3))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_snapshot_excludes_provider_bodies() {
        let body = br#"{
          "number":7,"title":"Review","url":"https://github.com/o/r/pull/7","state":"OPEN",
          "baseRefName":"main","headRefName":"topic","headRefOid":"0123456789abcdef0123456789abcdef01234567","isDraft":true,
          "comments":[{"id":"C1","body":"untrusted secret","author":{"login":"alice"},"url":"https://example/c1","updatedAt":"2026-01-01"}],
          "reviews":[],"statusCheckRollup":[]
        }"#;
        let snapshot = parse_github_snapshot(body, &[PullRequestActivityKind::Comment]).unwrap();
        let encoded = serde_json::to_string(&snapshot).unwrap();
        assert!(!encoded.contains("untrusted secret"));
        assert_eq!(snapshot.activities[0].provider_id, "C1");
        assert!(snapshot.is_draft);
    }

    #[test]
    fn legacy_status_context_preserves_state_link_and_head_identity() {
        let mut value = serde_json::json!({
            "number": 7, "headRefOid": "a".repeat(40),
            "statusCheckRollup": [{
                "__typename": "StatusContext", "context": "external-ci",
                "state": "FAILURE", "targetUrl": "https://ci.example/build",
                "description": "untrusted provider text"
            }]
        });
        let parse = |value: &serde_json::Value| {
            parse_github_snapshot(
                &serde_json::to_vec(value).unwrap(),
                &[PullRequestActivityKind::Check],
            )
            .unwrap()
        };
        let failed = parse(&value);
        assert_eq!(failed.activities.len(), 1);
        let activity = &failed.activities[0];
        assert_eq!(activity.state.as_deref(), Some("FAILURE"));
        assert_eq!(activity.url.as_deref(), Some("https://ci.example/build"));
        assert!(activity.provider_id.starts_with("status-context:"));
        assert_eq!(failed, parse(&value));
        assert!(
            !serde_json::to_string(&failed)
                .unwrap()
                .contains("untrusted provider text")
        );
        value["statusCheckRollup"][0]["state"] = "SUCCESS".into();
        assert_ne!(
            activity.provider_id,
            parse(&value).activities[0].provider_id
        );
        value["statusCheckRollup"][0]["state"] = "FAILURE".into();
        value["headRefOid"] = "b".repeat(40).into();
        assert_ne!(
            activity.provider_id,
            parse(&value).activities[0].provider_id
        );
        let later_head = parse(&value);
        value["statusCheckRollup"][0]["context"] = "different-ci".into();
        assert_ne!(
            later_head.activities[0].provider_id,
            parse(&value).activities[0].provider_id
        );
    }

    #[test]
    fn check_run_identity_stays_compatible_and_empty_conclusion_uses_status() {
        let mut value = serde_json::json!({
            "number": 7, "headRefOid": "a".repeat(40),
            "statusCheckRollup": [{"__typename": "CheckRun", "name": "CI",
                "conclusion": "SUCCESS", "status": "COMPLETED", "detailsUrl": "https://ci.example/1"}]
        });
        let parse = |value: &serde_json::Value| {
            parse_github_snapshot(
                &serde_json::to_vec(value).unwrap(),
                &[PullRequestActivityKind::Check],
            )
            .unwrap()
        };
        let stable =
            serde_json::to_vec(&("CI", Some("https://ci.example/1"), Some("SUCCESS"))).unwrap();
        let current = parse(&value);
        assert_eq!(
            current.activities[0].provider_id,
            format!("check:{:x}", Sha256::digest(stable))
        );
        value["statusCheckRollup"][0]["conclusion"] = "".into();
        value["statusCheckRollup"][0]["status"] = "IN_PROGRESS".into();
        assert_eq!(
            parse(&value).activities[0].state.as_deref(),
            Some("IN_PROGRESS")
        );
        value["statusCheckRollup"][0]["conclusion"] = serde_json::Value::Null;
        assert_eq!(
            parse(&value).activities[0].state.as_deref(),
            Some("IN_PROGRESS")
        );
    }

    #[test]
    fn merge_state_observation_tracks_both_tips_without_inventing_policy() {
        let mut value = serde_json::json!({
            "number": 7, "state": "OPEN", "url": "https://github.com/o/r/pull/7",
            "headRefOid": "a".repeat(40), "baseRefOid": "b".repeat(40),
            "mergeStateStatus": "CLEAN"
        });
        let parse = |value: &serde_json::Value, selected: &[PullRequestActivityKind]| {
            parse_github_snapshot(&serde_json::to_vec(value).unwrap(), selected).unwrap()
        };
        let kinds = &[PullRequestActivityKind::Check];
        let clean = parse(&value, kinds);
        value["mergeStateStatus"] = "DIRTY".into();
        let dirty = parse(&value, kinds);
        assert_eq!(dirty.activities.len(), 1);
        assert_eq!(
            dirty.activities[0].state.as_deref(),
            Some("merge_state:DIRTY")
        );
        assert_eq!(
            dirty.activities[0].url.as_deref(),
            Some("https://github.com/o/r/pull/7")
        );
        assert_ne!(activity_digest(&clean), activity_digest(&dirty));
        assert_eq!(dirty, parse(&value, kinds));
        assert_ne!(
            clean.activities[0].provider_id,
            dirty.activities[0].provider_id
        );
        value["baseRefOid"] = "c".repeat(40).into();
        let advanced_base = parse(&value, kinds);
        assert_ne!(
            dirty.activities[0].provider_id,
            advanced_base.activities[0].provider_id
        );
        value["headRefOid"] = "d".repeat(40).into();
        assert_ne!(
            advanced_base.activities[0].provider_id,
            parse(&value, kinds).activities[0].provider_id
        );
        value["mergeStateStatus"] = "BEHIND".into();
        assert_eq!(
            parse(&value, kinds).activities[0].state.as_deref(),
            Some("merge_state:BEHIND")
        );
        assert!(
            parse(&value, &[PullRequestActivityKind::Comment])
                .activities
                .is_empty()
        );
        for state in ["UNKNOWN", "", "unexpected"] {
            value["mergeStateStatus"] = state.into();
            assert!(parse(&value, kinds).activities.is_empty());
        }
        value["mergeStateStatus"] = "CLEAN".into();
        for base in ["", "short", &"z".repeat(40)] {
            value["baseRefOid"] = base.into();
            assert!(parse(&value, kinds).activities.is_empty());
        }
    }

    #[test]
    fn activity_digest_is_deterministic_across_provider_order() {
        let mut snapshot = PullRequestSnapshot {
            number: 1,
            title: "x".into(),
            url: "u".into(),
            state: "open".into(),
            target_branch: "main".into(),
            head_branch: "x".into(),
            head_sha: "a".repeat(40),
            is_draft: false,
            created_at_ms: None,
            merged_at_ms: None,
            activities: vec![
                PullRequestActivityMetadata {
                    kind: PullRequestActivityKind::Review,
                    provider_id: "2".into(),
                    author: None,
                    state: None,
                    url: None,
                    updated_at: None,
                },
                PullRequestActivityMetadata {
                    kind: PullRequestActivityKind::Comment,
                    provider_id: "1".into(),
                    author: None,
                    state: None,
                    url: None,
                    updated_at: None,
                },
            ],
        };
        let first = activity_digest(&snapshot);
        snapshot.activities.reverse();
        assert_eq!(first, activity_digest(&snapshot));
    }
}
