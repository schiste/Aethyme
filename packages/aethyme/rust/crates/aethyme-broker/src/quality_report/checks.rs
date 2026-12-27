//! Validating identifiers and finding the section.

use super::*;

pub(super) fn quality_report_section_range(body: &str) -> Option<(usize, usize)> {
    let start = body.find(QUALITY_REPORT_SECTION_MARKER)?;
    let end_marker = body[start..].find(QUALITY_REPORT_SECTION_END_MARKER)?;
    let end = start + end_marker + QUALITY_REPORT_SECTION_END_MARKER.len();
    Some((start, end))
}

pub(super) fn validate_repository(repository: &str) -> Result<(), QualityReportError> {
    if repository.is_empty()
        || repository.len() > 256
        || repository.matches('/').count() != 1
        || repository.split('/').any(|part| {
            part.is_empty()
                || part == "."
                || part == ".."
                || !part
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
        })
    {
        return Err(QualityReportError::Invalid(
            "repository must be an owner/name identifier".into(),
        ));
    }
    Ok(())
}

pub(super) fn validate_sha(field: &str, value: &str) -> Result<(), QualityReportError> {
    if !(value.len() == 40 || value.len() == 64) || !is_hex(value) {
        return Err(QualityReportError::Invalid(format!(
            "{field} must be a full hexadecimal commit SHA"
        )));
    }
    Ok(())
}

pub(super) fn validate_token(
    field: &str,
    value: &str,
    max: usize,
) -> Result<(), QualityReportError> {
    if value.is_empty()
        || value.len() > max
        || value.chars().any(|character| character.is_control())
    {
        return Err(QualityReportError::Invalid(format!(
            "{field} must be non-empty, bounded, and free of control characters"
        )));
    }
    Ok(())
}
