//! Checking, redacting and escaping published text.

use super::*;

pub(super) fn validate_publication_text(
    field: &str,
    value: &str,
    max: usize,
) -> Result<(), QualityReportError> {
    validate_token(field, value, max)?;
    if value.contains('\n') || value.contains('\r') {
        return Err(QualityReportError::Invalid(format!(
            "{field} must be a single-line publication reference"
        )));
    }
    Ok(())
}

pub(super) fn is_hex(value: &str) -> bool {
    value.chars().all(|character| character.is_ascii_hexdigit())
}

pub(super) fn redact_publication_text(value: &str) -> String {
    let redacted = crate::text_redaction::redact_secrets(value);
    // Publication additionally hides local paths, which local diagnostics keep.
    if [
        "/Users/",
        "/home/",
        "/tmp/",
        "/private/tmp/",
        "/var/folders/",
        "C:\\",
        "C:/",
        "\\\\Users\\",
    ]
    .iter()
    .any(|marker| redacted.contains(marker))
    {
        return "[redacted-path]".into();
    }
    redacted
}

pub(super) fn escape_inline(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('`', "\\`")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
