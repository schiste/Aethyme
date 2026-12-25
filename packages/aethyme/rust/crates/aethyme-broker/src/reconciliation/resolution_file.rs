//! The operator resolution file and its template.

use super::*;

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IntegrationReconcileResolutionFile {
    pub(super) schema_version: u32,
    pub(super) upstream_ref: String,
    pub(super) upstream_commit: String,
    pub(super) old_integration: String,
    pub(super) operator: String,
    #[serde(default)]
    pub(super) resolutions: Vec<IntegrationReconcileResolution>,
    #[serde(default)]
    pub(super) unrecorded_resolutions: Vec<IntegrationReconcileUnrecordedResolution>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IntegrationReconcileResolution {
    pub(super) queue_entry_id: i64,
    pub(super) old_merge_commit: String,
    pub(super) classification: IntegrationReconcileClassification,
    pub(super) reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationReconcileUnrecordedDisposition {
    PreserveAndReplay,
    ReplacedByExactUpstreamSha,
    DropBecauseContentEmpty,
    /// The commit is preserved on a pushed branch or an open pull request,
    /// so integration may drop it without replay (#464).
    TrackedElsewhere,
}

impl IntegrationReconcileUnrecordedDisposition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreserveAndReplay => "preserve_and_replay",
            Self::ReplacedByExactUpstreamSha => "replaced_by_exact_upstream_sha",
            Self::DropBecauseContentEmpty => "drop_because_content_empty",
            Self::TrackedElsewhere => "tracked_elsewhere",
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IntegrationReconcileUnrecordedResolution {
    pub(super) integration_commit: String,
    pub(super) disposition: IntegrationReconcileUnrecordedDisposition,
    #[serde(default)]
    pub(super) upstream_commit: Option<String>,
    /// `tracked_elsewhere`: the pushed branch that preserves the commit.
    #[serde(default)]
    pub(super) tracked_branch: Option<String>,
    /// `tracked_elsewhere`: the open pull request whose head preserves it.
    #[serde(default)]
    pub(super) pull_request: Option<u64>,
    pub(super) reason: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileResolutionTemplateDocument {
    pub schema_version: u32,
    pub upstream_ref: String,
    pub upstream_commit: String,
    pub old_integration: String,
    pub operator: Option<String>,
    pub resolutions: Vec<IntegrationReconcileRecordedResolutionTemplate>,
    pub unrecorded_resolutions: Vec<IntegrationReconcileUnrecordedResolutionTemplate>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileRecordedResolutionTemplate {
    pub queue_entry_id: i64,
    pub old_merge_commit: String,
    pub classification: Option<IntegrationReconcileClassification>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileUnrecordedResolutionTemplate {
    pub integration_commit: String,
    pub disposition: Option<IntegrationReconcileUnrecordedDisposition>,
    pub upstream_commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracked_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileUnrecordedDispositionRule {
    pub value: String,
    pub upstream_commit: String,
    pub condition: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileResolutionContract {
    pub schema_version: u32,
    pub operator: String,
    pub reason: String,
    pub recorded_classification_allowed_values: Vec<String>,
    pub unrecorded_dispositions: Vec<IntegrationReconcileUnrecordedDispositionRule>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileRecordedResolutionEvidence {
    pub queue_entry_id: i64,
    pub old_merge_commit: String,
    pub files: Vec<String>,
    pub conflicts: Vec<String>,
    pub evidence: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileUnrecordedResolutionEvidence {
    pub integration_commit: String,
    pub content_empty: bool,
    pub equivalence: IntegrationReconcileEquivalence,
    pub matching_commits: Vec<String>,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileResolutionTemplate {
    pub document: IntegrationReconcileResolutionTemplateDocument,
    pub field_contract: IntegrationReconcileResolutionContract,
    pub recorded_evidence: Vec<IntegrationReconcileRecordedResolutionEvidence>,
    pub unrecorded_evidence: Vec<IntegrationReconcileUnrecordedResolutionEvidence>,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IntegrationReconcileUnrecordedResolutionAudit {
    pub disposition: IntegrationReconcileUnrecordedDisposition,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_commit: Option<String>,
    /// Where a `tracked_elsewhere` commit was proven to survive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracked_elsewhere: Option<IntegrationReconcileTrackedElsewhere>,
    pub operator: String,
    pub reason: String,
    pub resolution_file: String,
}

/// Evidence that an unrecorded integration commit survives outside
/// integration (#464): the remote branch as the remote reported it, the pull
/// request when one was named, and how the commit is contained there.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IntegrationReconcileTrackedElsewhere {
    pub remote: String,
    pub branch: String,
    pub remote_commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<u64>,
    /// `ancestor` when the commit itself is reachable from the branch,
    /// `patch_id` when a commit with the same patch is.
    pub containment: &'static str,
    pub matching_commit: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileResolutionAudit {
    pub operator: String,
    pub reason: String,
    pub resolution_file: String,
    pub upstream_commit: String,
    pub old_integration: String,
}
