//! Parsing and validating the reviewed report.

use super::*;

pub(super) fn parse_reviewed_report(
    bytes: &[u8],
    relative: &str,
) -> Result<ReviewedIssueArtifact, ReportFileError> {
    if relative.ends_with(".issue.json") {
        let rendered = serde_json::from_slice::<IssueFormRenderResult>(bytes).map_err(|_| {
            ReportFileError::InvalidArtifact {
                path: relative.into(),
                reason: "expected an F4 issue-form render produced with `report render --json`"
                    .into(),
            }
        })?;
        return Ok(ReviewedIssueArtifact {
            schema_version: rendered.schema_version,
            issue_title: rendered.issue_title,
            report_digest: rendered.report_digest,
            form_path: rendered.form_path,
            fields: rendered.fields,
            markdown: rendered.markdown,
        });
    }

    let source = std::str::from_utf8(bytes).map_err(|_| ReportFileError::InvalidArtifact {
        path: relative.into(),
        reason: "reviewed Markdown report is not UTF-8".into(),
    })?;
    let prefix = format!("<!-- {ISSUE_REVIEW_ARTIFACT_MARKER}\n");
    let (metadata, markdown) = source
        .strip_prefix(&prefix)
        .and_then(|remainder| remainder.split_once("\n-->\n"))
        .ok_or_else(|| ReportFileError::InvalidArtifact {
            path: relative.into(),
            reason: "missing reviewed-report metadata envelope".into(),
        })?;
    let metadata = serde_json::from_str::<IssueReviewArtifactMetadata>(metadata).map_err(|_| {
        ReportFileError::InvalidArtifact {
            path: relative.into(),
            reason: "invalid reviewed-report metadata envelope".into(),
        }
    })?;
    Ok(ReviewedIssueArtifact {
        schema_version: metadata.schema_version,
        issue_title: metadata.issue_title,
        report_digest: metadata.report_digest,
        form_path: metadata.form_path,
        fields: metadata.fields,
        markdown: markdown.into(),
    })
}

pub(super) fn validate_reviewed_report(
    artifact: &ReviewedIssueArtifact,
) -> Result<(), ReportFileError> {
    if artifact.schema_version != crate::ISSUE_REVIEW_ARTIFACT_SCHEMA_VERSION
        && artifact.schema_version != crate::ISSUE_FORM_RENDER_SCHEMA_VERSION
    {
        return Err(ReportFileError::InvalidArtifact {
            path: artifact.form_path.clone(),
            reason: format!(
                "unsupported render schema {}; expected {}",
                artifact.schema_version,
                crate::ISSUE_FORM_RENDER_SCHEMA_VERSION
            ),
        });
    }
    validate_confirmation(&artifact.report_digest)?;
    let title = artifact.issue_title.trim();
    if title.is_empty() || title.len() > 256 || title.chars().any(char::is_control) {
        return Err(ReportFileError::InvalidArtifact {
            path: artifact.form_path.clone(),
            reason: "issue title must be 1-256 characters on one line".into(),
        });
    }
    if artifact.markdown.trim().is_empty()
        || artifact
            .markdown
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(ReportFileError::InvalidArtifact {
            path: artifact.form_path.clone(),
            reason: "issue body must be non-empty text without unsupported control characters"
                .into(),
        });
    }
    let missing = artifact
        .fields
        .iter()
        .filter(|field| field.required)
        .filter_map(|field| {
            let label = field.label.as_deref()?;
            let answer = markdown_section(&artifact.markdown, label);
            let still_unfilled = answer.is_none_or(|answer| {
                answer.trim().is_empty()
                    || answer
                        .lines()
                        .any(|line| line.trim_start().starts_with("> Unfilled:"))
            });
            still_unfilled.then(|| field.id.clone().unwrap_or_else(|| label.into()))
        })
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(ReportFileError::RequiredFieldsUnfilled(missing.join(", ")));
    }
    Ok(())
}

pub(super) fn markdown_section<'a>(markdown: &'a str, label: &str) -> Option<&'a str> {
    let heading = format!("## {label}");
    let mut cursor = 0;
    let mut content_start = None;
    for segment in markdown.split_inclusive('\n') {
        let line = segment.trim_end_matches(['\r', '\n']);
        if let Some(start) = content_start
            && line.starts_with("## ")
        {
            return Some(&markdown[start..cursor]);
        }
        if line == heading {
            content_start = Some(cursor + segment.len());
        }
        cursor += segment.len();
    }
    content_start.map(|start| &markdown[start..])
}
