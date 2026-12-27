//! Offline rendering of captured reports into repository-owned GitHub issue forms.
//!
//! This module deliberately depends only on local files and the allowlisted report
//! schema. It does not open broker state, execute Git, or construct a network client.

use crate::{
    ReportCaptureError, ReportDocument, ReportInspection, ReportLastFailure, ReportSnapshot,
    show_report,
};
use std::fmt::Write as _;
use std::io::Write as IoWrite;
use std::path::{Component, Path};

mod failures;
mod markdown;
mod options;
mod read;
mod render;
mod sections;
mod values;
mod write;

use failures::render_gates;
use failures::render_last_failure;
use failures::render_session;
use markdown::append_answer;
use markdown::append_unfilled;
#[cfg(test)]
use markdown::code_fence;
use markdown::indent_markdown;
use read::field_kind;
#[cfg(test)]
use read::issue_form_filename;
use read::read_issue_form;
pub use render::render_issue_form;
use sections::append_static_markdown;
use sections::render_diagnostics;
use sections::render_events;
use sections::render_operations;
use values::mapped_value;
use values::render_environment;
pub use write::write_issue_form_render_atomic;

pub const ISSUE_FORM_RENDER_SCHEMA_VERSION: u32 = 1;

pub const ISSUE_REVIEW_ARTIFACT_SCHEMA_VERSION: u32 = 1;

pub(crate) const ISSUE_REVIEW_ARTIFACT_MARKER: &str = "aethyme-issue-report-v1";

const ISSUE_FORM_MAX_BYTES: u64 = 1024 * 1024;

const ISSUE_FORM_DIRECTORY: &str = ".github/ISSUE_TEMPLATE";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueFormFieldKind {
    Input,
    Textarea,
    Dropdown,
    Checkboxes,
    Markdown,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueFormFieldStatus {
    Mapped,
    Unfilled,
    Static,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IssueFormRenderedField {
    pub id: Option<String>,
    pub label: Option<String>,
    pub kind: IssueFormFieldKind,
    pub required: bool,
    pub status: IssueFormFieldStatus,
}

/// Complete local render result. `valid` is false when one or more required
/// answer fields remain unfilled; the Markdown is still returned for review.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IssueFormRenderResult {
    pub schema_version: u32,
    pub report_path: String,
    pub report_digest: String,
    pub form_path: String,
    pub form_name: String,
    pub issue_title: String,
    pub valid: bool,
    pub missing_required: Vec<String>,
    pub fields: Vec<IssueFormRenderedField>,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IssueFormWriteResult {
    pub path: String,
    pub sha256: String,
    pub bytes: usize,
    pub valid: bool,
    pub missing_required: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct IssueReviewArtifactMetadata {
    pub schema_version: u32,
    pub issue_title: String,
    pub report_digest: String,
    pub form_path: String,
    pub fields: Vec<IssueFormRenderedField>,
}

#[derive(Debug, serde::Deserialize)]
struct IssueForm {
    name: String,
    #[serde(default)]
    title: String,
    body: Vec<IssueFormItem>,
}

#[derive(Debug, serde::Deserialize)]
struct IssueFormItem {
    #[serde(rename = "type")]
    item_type: String,
    id: Option<String>,
    #[serde(default)]
    attributes: IssueFormAttributes,
    #[serde(default)]
    validations: IssueFormValidations,
}

#[derive(Debug, Default, serde::Deserialize)]
struct IssueFormAttributes {
    label: Option<String>,
    value: Option<String>,
    render: Option<String>,
    #[serde(default)]
    options: Vec<IssueFormOption>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
enum IssueFormOption {
    Label(String),
    Detailed {
        label: String,
        #[serde(default)]
        required: bool,
    },
}

#[derive(Debug, Default, serde::Deserialize)]
struct IssueFormValidations {
    #[serde(default)]
    required: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_accepts_only_yml_files_in_the_issue_template_directory() {
        assert_eq!(
            issue_form_filename(Path::new("bug.yml")).unwrap(),
            "bug.yml"
        );
        assert_eq!(
            issue_form_filename(Path::new(".github/ISSUE_TEMPLATE/bug.yml")).unwrap(),
            "bug.yml"
        );
        for path in [
            "../bug.yml",
            "/tmp/bug.yml",
            "nested/bug.yml",
            "bug.yaml",
            "config.yml/extra",
        ] {
            assert!(
                issue_form_filename(Path::new(path)).is_err(),
                "accepted {path}"
            );
        }
    }

    #[test]
    fn code_fence_is_longer_than_any_fence_in_the_value() {
        assert_eq!(code_fence("plain"), "```");
        assert_eq!(code_fence("before ``` after"), "````");
    }
}
