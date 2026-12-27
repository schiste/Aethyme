//! Provider-neutral quality-report publication for pull requests.
//!
//! A quality report is evidence produced by a repository-owned runner. The
//! broker validates its provenance, removes unsafe presentation fields, and
//! produces an idempotent publication action. It never runs a gate and never
//! turns a local report into a merge-protection signal.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::Path;

mod actions;
mod checks;
mod digest;
mod gate_names;
mod names;
mod publish;
mod render;
mod section;
mod text;
mod validate;

use checks::quality_report_section_range;
use checks::validate_repository;
use checks::validate_sha;
use checks::validate_token;
pub use publish::plan_quality_report;
pub use publish::publish_quality_report;
pub use render::render_quality_report;
pub use section::merge_quality_report_section;
pub use section::preserve_quality_report_section;
use text::escape_inline;
use text::is_hex;
use text::redact_publication_text;
use text::validate_publication_text;

pub const QUALITY_REPORT_SCHEMA_VERSION: u32 = 1;

/// Marker for the quality section inside Aethyme's one owned review comment.
pub const QUALITY_REPORT_SECTION_MARKER: &str = "<!-- aethyme:quality-report -->";

pub const QUALITY_REPORT_SECTION_END_MARKER: &str = "<!-- aethyme:quality-report:end -->";

/// Kept as an alias for callers that used the initial draft name. It is not a
/// comment-ownership marker: `<!-- aethyme:review -->` remains the only owned
/// pull-request comment marker.
pub const QUALITY_REPORT_COMMENT_MARKER: &str = QUALITY_REPORT_SECTION_MARKER;

pub const QUALITY_REPORT_MAX_GATES: usize = 256;

pub const QUALITY_REPORT_MAX_BODY_BYTES: usize = 48 * 1024;

pub const QUALITY_REPORT_MAX_INPUT_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityReportSource {
    Local,
    Ci,
    Queue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityReportStatus {
    Complete,
    Partial,
    Failed,
    Unavailable,
    Stale,
    Malformed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QualityReportRoute {
    FastTrack,
    Affected,
    Standard,
    FullSuite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityGateStatus {
    Passed,
    Failed,
    Cached,
    Skipped,
    Cancelled,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityGateCache {
    Hit,
    Miss,
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualityReportScope {
    pub files: u64,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualityReportTotals {
    pub gates: u64,
    pub passed: u64,
    pub failed: u64,
    pub cached: u64,
    pub skipped: u64,
    pub duration_ms: u64,
    pub queue_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualityGateEvidence {
    pub id: String,
    pub status: QualityGateStatus,
    pub duration_ms: u64,
    pub cache: QualityGateCache,
    #[serde(default)]
    pub rerun: Option<String>,
    #[serde(default)]
    pub artifact: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualityReportProvenance {
    pub runner_version: String,
    pub policy_version: String,
    pub report_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualityReport {
    pub schema_version: u32,
    pub repository: String,
    pub pull_request: i64,
    pub revision: String,
    pub base_revision: String,
    pub source: QualityReportSource,
    pub status: QualityReportStatus,
    pub route: QualityReportRoute,
    pub scope: QualityReportScope,
    pub totals: QualityReportTotals,
    pub gates: Vec<QualityGateEvidence>,
    pub provenance: QualityReportProvenance,
}

#[derive(Debug, thiserror::Error)]
pub enum QualityReportError {
    #[error("cannot read quality report {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("quality report JSON is invalid: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("quality report is invalid: {0}")]
    Invalid(String),
    #[error("quality report provenance does not match the pull request: {0}")]
    ProvenanceMismatch(String),
    #[error("quality report publication failed: {0}")]
    Provider(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QualityReportComment {
    pub id: i64,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QualityReportPublicationFacts {
    pub repository: String,
    pub pull_request: i64,
    pub head_revision: String,
    pub base_revision: String,
    pub owned_comment: Option<QualityReportComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum QualityReportPublicationAction {
    CreateComment { body: String },
    UpdateComment { comment_id: i64, body: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QualityReportPublicationPlan {
    pub report_digest: String,
    pub status: QualityReportStatus,
    pub action: Option<QualityReportPublicationAction>,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QualityReportPublicationReceipt {
    pub report_digest: String,
    pub action: String,
    pub external_id: Option<String>,
}

/// Provider-neutral write seam. Tests and non-GitHub adapters can implement
/// this without shelling out. The CLI's GitHub adapter turns the same action
/// into one coordinated `gh` operation.
pub trait QualityReportPublisher {
    fn create_comment(&mut self, pull_request: i64, body: &str) -> Result<String, String>;
    fn update_comment(&mut self, comment_id: i64, body: &str) -> Result<String, String>;
}

#[cfg(test)]
mod tests {

    /// Redaction must cut at the earliest secret in the text, not at whichever
    /// marker is listed first. Ordering the cut by the marker list published
    /// everything that appeared before the matched one.
    #[test]
    fn redaction_cuts_at_the_first_secret_in_the_text() {
        let redacted = redact_publication_text("make ci PASSWORD=hunter2 TOKEN=ghp_abc");
        assert!(
            !redacted.contains("hunter2"),
            "a secret before the matched marker was published: {redacted}"
        );
        assert!(redacted.starts_with("make ci "));
        assert!(redacted.ends_with("[redacted]"));

        // And in the other order, so the test cannot pass by luck of the list.
        let redacted = redact_publication_text("run TOKEN=ghp_abc PASSWORD=hunter2");
        assert!(!redacted.contains("ghp_abc"), "got {redacted}");
        assert!(!redacted.contains("hunter2"), "got {redacted}");
    }
    use super::*;

    fn report() -> QualityReport {
        QualityReport {
            schema_version: QUALITY_REPORT_SCHEMA_VERSION,
            repository: "owner/repo".into(),
            pull_request: 7,
            revision: "a".repeat(40),
            base_revision: "b".repeat(40),
            source: QualityReportSource::Local,
            status: QualityReportStatus::Complete,
            route: QualityReportRoute::Affected,
            scope: QualityReportScope {
                files: 2,
                digest: "c".repeat(64),
            },
            totals: QualityReportTotals {
                gates: 2,
                passed: 1,
                failed: 0,
                cached: 1,
                skipped: 1,
                duration_ms: 42,
                queue_ms: 3,
            },
            gates: vec![
                QualityGateEvidence {
                    id: "lint".into(),
                    status: QualityGateStatus::Passed,
                    duration_ms: 20,
                    cache: QualityGateCache::Miss,
                    rerun: Some("cargo test".into()),
                    artifact: Some("logs/lint.txt".into()),
                },
                QualityGateEvidence {
                    id: "unit".into(),
                    status: QualityGateStatus::Skipped,
                    duration_ms: 0,
                    cache: QualityGateCache::Hit,
                    rerun: Some("/Users/secret/project/run --token=ghp_secret".into()),
                    artifact: Some("/tmp/private.log".into()),
                },
            ],
            provenance: QualityReportProvenance {
                runner_version: "runner-1".into(),
                policy_version: "policy-1".into(),
                report_digest: String::new(),
            },
        }
        .with_computed_digest()
    }

    #[test]
    fn validates_digest_totals_and_renders_idempotently() {
        let report = report();
        report.validate().unwrap();
        assert_eq!(
            render_quality_report(&report),
            render_quality_report(&report)
        );
        assert!(render_quality_report(&report).contains("quality-report"));
    }

    #[test]
    fn publication_is_bound_and_idempotent() {
        let report = report();
        let facts = QualityReportPublicationFacts {
            repository: "owner/repo".into(),
            pull_request: 7,
            head_revision: "a".repeat(40),
            base_revision: "b".repeat(40),
            ..Default::default()
        };
        let plan = plan_quality_report(&report, &facts).unwrap();
        assert!(matches!(
            plan.action,
            Some(QualityReportPublicationAction::CreateComment { .. })
        ));
        let body = match plan.action.as_ref().unwrap() {
            QualityReportPublicationAction::CreateComment { body } => body.clone(),
            _ => unreachable!(),
        };
        let same = plan_quality_report(
            &report,
            &QualityReportPublicationFacts {
                owned_comment: Some(QualityReportComment { id: 3, body }),
                ..facts.clone()
            },
        )
        .unwrap();
        assert!(same.action.is_none());
    }

    #[test]
    fn publication_updates_the_single_owned_review_comment() {
        let report = report();
        let existing_body = format!(
            "{}\n### Aethyme review\n\n- ✓ **security** — satisfied\n",
            crate::COMMENT_MARKER
        );
        let plan = plan_quality_report(
            &report,
            &QualityReportPublicationFacts {
                repository: "owner/repo".into(),
                pull_request: 7,
                head_revision: "a".repeat(40),
                base_revision: "b".repeat(40),
                owned_comment: Some(QualityReportComment {
                    id: 11,
                    body: existing_body,
                }),
            },
        )
        .unwrap();
        let Some(QualityReportPublicationAction::UpdateComment { body, .. }) = plan.action else {
            panic!("quality evidence must edit the existing owned review comment");
        };
        assert_eq!(body.matches(crate::COMMENT_MARKER).count(), 1);
        assert_eq!(body.matches(QUALITY_REPORT_SECTION_MARKER).count(), 1);
        assert!(body.contains("security"));
    }

    #[test]
    fn stale_and_partial_reports_are_visibly_neutral_and_redacted() {
        let mut report = report();
        report.status = QualityReportStatus::Stale;
        report.gates[0].rerun = Some("/Users/christophe/token=ghp_secret".into());
        report.provenance.report_digest.clear();
        report = report.with_computed_digest();
        let body = render_quality_report(&report);
        assert!(body.contains("NEUTRAL"));
        assert!(!body.contains("/Users/christophe"));
        assert!(!body.contains("ghp_secret"));
        assert!(!body.contains("token="));
    }

    struct FakePublisher {
        calls: Vec<String>,
    }

    impl QualityReportPublisher for FakePublisher {
        fn create_comment(&mut self, _pull_request: i64, _body: &str) -> Result<String, String> {
            self.calls.push("create".into());
            Ok("comment-1".into())
        }

        fn update_comment(&mut self, _comment_id: i64, _body: &str) -> Result<String, String> {
            self.calls.push("update".into());
            Ok("comment-1".into())
        }
    }

    #[test]
    fn fake_publisher_contract_calls_one_idempotent_action() {
        let report = report();
        let facts = QualityReportPublicationFacts {
            repository: "owner/repo".into(),
            pull_request: 7,
            head_revision: "a".repeat(40),
            base_revision: "b".repeat(40),
            ..Default::default()
        };
        let plan = plan_quality_report(&report, &facts).unwrap();
        let mut publisher = FakePublisher { calls: Vec::new() };
        let receipt = publish_quality_report(&plan, 7, &mut publisher).unwrap();
        assert_eq!(receipt.action, "create_comment");
        assert_eq!(publisher.calls, vec!["create"]);
    }

    #[test]
    fn fake_publisher_contract_updates_the_owned_comment_in_place() {
        let report = report();
        let plan = plan_quality_report(
            &report,
            &QualityReportPublicationFacts {
                repository: "owner/repo".into(),
                pull_request: 7,
                head_revision: "a".repeat(40),
                base_revision: "b".repeat(40),
                owned_comment: Some(QualityReportComment {
                    id: 3,
                    body: format!("{}\nold", crate::COMMENT_MARKER),
                }),
            },
        )
        .unwrap();
        let mut publisher = FakePublisher { calls: Vec::new() };
        let receipt = publish_quality_report(&plan, 7, &mut publisher).unwrap();
        assert_eq!(receipt.action, "update_comment");
        assert_eq!(publisher.calls, vec!["update"]);
    }
}
