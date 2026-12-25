//! Validating an event envelope.

use super::*;

pub(super) fn validate_envelope(
    event: &ExternalEventEnvelope,
    received_at: i64,
) -> Result<(), ExternalEventError> {
    if event.schema_version != EXTERNAL_EVENT_SCHEMA_VERSION {
        return Err(ExternalEventError::UnsupportedSchema {
            found: event.schema_version,
            expected: EXTERNAL_EVENT_SCHEMA_VERSION,
        });
    }
    validate_identifier("provider_event_id", &event.provider_event_id, 128, b"._:-")?;
    validate_identifier("event_type", &event.event_type, 64, b"_-")?;
    validate_repository(&event.repository)?;
    validate_identifier("target_branch", &event.target_branch, 200, b"._/-")?;
    if event.pr_number <= 0 {
        return Err(ExternalEventError::InvalidField {
            field: "pr_number",
            reason: "must be positive".into(),
        });
    }
    if event.commit_sha.len() != 40
        || !event
            .commit_sha
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(ExternalEventError::InvalidField {
            field: "commit_sha",
            reason: "must be a full 40-character hexadecimal object ID".into(),
        });
    }
    if event.occurred_at <= 0 || event.occurred_at > received_at + EXTERNAL_EVENT_MAX_FUTURE_SKEW_MS
    {
        return Err(ExternalEventError::InvalidField {
            field: "occurred_at",
            reason: "must be positive and no more than five minutes in the future".into(),
        });
    }
    if event.verified_source.verified_at <= 0
        || event.verified_source.verified_at > received_at + EXTERNAL_EVENT_MAX_FUTURE_SKEW_MS
    {
        return Err(ExternalEventError::InvalidField {
            field: "verified_source.verified_at",
            reason: "must be positive and no more than five minutes in the future".into(),
        });
    }
    if event.normalized_digest.len() != 64
        || !event
            .normalized_digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ExternalEventError::InvalidDigest);
    }
    Ok(())
}

fn validate_identifier(
    field: &'static str,
    value: &str,
    maximum: usize,
    punctuation: &[u8],
) -> Result<(), ExternalEventError> {
    if value.is_empty()
        || value.len() > maximum
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || punctuation.contains(&byte))
    {
        return Err(ExternalEventError::InvalidField {
            field,
            reason: format!("must contain 1..={maximum} allowlisted ASCII identifier bytes"),
        });
    }
    Ok(())
}

fn validate_repository(value: &str) -> Result<(), ExternalEventError> {
    if value.len() > 300
        || value.starts_with('/')
        || value.ends_with('/')
        || value.contains("..")
        || value.split('/').count() < 3
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'/'))
    {
        return Err(ExternalEventError::InvalidField {
            field: "repository",
            reason: "must be a canonical host/owner/repository coordination identity".into(),
        });
    }
    Ok(())
}

pub(super) fn remediation(event: &ExternalEventRecord) -> Option<String> {
    event.status.is_unresolved().then(|| {
        format!(
            "aethyme broker advanced external-events reconcile {} --outcome <assign|ignore> --reason <text> [--session <id>]",
            event.id
        )
    })
}
