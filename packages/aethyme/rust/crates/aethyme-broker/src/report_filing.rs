//! Digest-confirmed filing of reviewed issue-form renders through the durable
//! coordinated GitHub operation layer.

use crate::issue_form::{ISSUE_REVIEW_ARTIFACT_MARKER, IssueReviewArtifactMetadata};
use crate::report::{
    ReportFilingIndex, ensure_safe_reports_directory, load_filing_index, sha256_hex,
};
use crate::{
    Broker, BrokerOpError, CoordinatedCommand, IssueFormRenderResult, IssueFormRenderedField,
    OperationEffect, OperationProvider, OperationStatus, REPORT_FILINGS_FILENAME, REPORT_MAX_BYTES,
};
use serde_json::json;
use std::io::Write;
use std::path::{Component, Path};

mod file;
mod parse;
mod record;
mod reviewed;

pub use file::file_reviewed_report;
#[cfg(test)]
use parse::markdown_section;
use parse::parse_reviewed_report;
use parse::validate_reviewed_report;
use record::parse_issue_identity;
use record::persist_filing_record;
use reviewed::read_reviewed_report;
use reviewed::reviewed_report_path;
use reviewed::validate_confirmation;

pub const REPORT_FILE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportFileState {
    Filed,
    ReconciliationRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReportFileResult {
    pub schema_version: u32,
    pub path: String,
    /// SHA-256 of the exact reviewed F4 artifact confirmed for this command.
    pub digest: String,
    /// SHA-256 of the original allowlist-only captured report.
    pub report_digest: String,
    pub repository: String,
    pub operation_id: i64,
    pub operation_status: OperationStatus,
    pub state: ReportFileState,
    pub issue_number: Option<u64>,
    pub issue_url: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReportFileError {
    #[error(
        "invalid report digest confirmation {0:?}; expected 64 lowercase hexadecimal characters"
    )]
    InvalidConfirmation(String),
    #[error(
        "reviewed report changed after confirmation: expected {expected}, current digest is {actual}"
    )]
    DigestMismatch { expected: String, actual: String },
    #[error(
        "invalid reviewed report path {0:?}; use an .issue.md/.issue.json filename or .aethyme/reports/<filename>.issue.md"
    )]
    InvalidPath(String),
    #[error("reviewed report not found: {0}")]
    NotFound(String),
    #[error("invalid reviewed report {path}: {reason}")]
    InvalidArtifact { path: String, reason: String },
    #[error("reviewed report still has required unfilled fields: {0}")]
    RequiredFieldsUnfilled(String),
    #[error("reviewed report digest {digest} is already filed")]
    AlreadyFiled { digest: String },
    #[error(
        "source report digest {digest} already has completed filing operation {operation_id} ({status}); do not create another issue"
    )]
    PreviouslyCompleted {
        digest: String,
        operation_id: i64,
        status: &'static str,
    },
    #[error(transparent)]
    Capture(#[from] crate::ReportCaptureError),
    #[error(transparent)]
    Operation(#[from] BrokerOpError),
    #[error(transparent)]
    Store(#[from] crate::BrokerError),
    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone)]
struct IssueIdentity {
    number: u64,
    url: String,
}

struct ReviewedIssueArtifact {
    schema_version: u32,
    issue_title: String,
    report_digest: String,
    form_path: String,
    fields: Vec<IssueFormRenderedField>,
    markdown: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_url_parser_accepts_github_and_enterprise_hosts() {
        for url in [
            "https://github.com/owner/repo/issues/42\n",
            "https://github.example/owner/repo/issues/42\n",
        ] {
            let issue = parse_issue_identity(url.as_bytes(), "owner/repo").unwrap();
            assert_eq!(issue.number, 42);
            assert_eq!(issue.url, url.trim());
        }
    }

    #[test]
    fn issue_url_parser_rejects_mismatched_or_unidentified_results() {
        for output in [
            "",
            "created\n",
            "http://github.com/owner/repo/issues/42\n",
            "https://github.com/other/repo/issues/42\n",
            "https://github.com/owner/repo/issues/not-a-number\n",
        ] {
            assert!(parse_issue_identity(output.as_bytes(), "owner/repo").is_err());
        }
    }

    #[test]
    fn reviewed_required_sections_must_replace_unfilled_markers() {
        assert!(
            markdown_section("## Summary\n\nDone\n\n## Next\n\nValue\n", "Summary")
                .is_some_and(|section| section.contains("Done"))
        );
        assert!(markdown_section("## Other\n\nDone\n", "Summary").is_none());
    }
}
