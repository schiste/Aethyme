//! Parsing what `broker operations` is asked for.

use super::*;

pub(in super::super) fn parse_operation_effect(
    value: Option<&str>,
) -> Result<Option<crate::OperationEffect>, UsageError> {
    value
        .map(|value| {
            crate::OperationEffect::parse(value).map_err(|_| {
                UsageError::Message("--effect must be read, write, or destructive".into())
            })
        })
        .transpose()
}

pub(in super::super) fn operation_history_query(
    parsed: &Parsed,
) -> Result<crate::OperationHistoryQuery, UsageError> {
    let limit = parsed
        .limit
        .unwrap_or(crate::DEFAULT_OPERATION_HISTORY_LIMIT);
    if limit == 0 || limit > crate::MAX_OPERATION_HISTORY_LIMIT {
        return Err(UsageError::Message(format!(
            "--limit must be between 1 and {}",
            crate::MAX_OPERATION_HISTORY_LIMIT
        )));
    }
    if parsed.before.is_some_and(|id| id <= 0) {
        return Err(UsageError::Message(
            "--before must be a positive operation id".into(),
        ));
    }
    let status = parsed
        .status
        .as_deref()
        .map(|value| {
            crate::OperationStatus::parse(value).map_err(|_| {
                UsageError::Message(
                    "--status must be prepared, running, succeeded, failed, outcome_unknown, reconciled_succeeded, or reconciled_failed".into(),
                )
            })
        })
        .transpose()?;
    let provider = parsed
        .provider
        .as_deref()
        .map(|value| {
            crate::OperationProvider::parse(value)
                .map_err(|_| UsageError::Message("--provider must be git or github".into()))
        })
        .transpose()?;
    Ok(crate::OperationHistoryQuery {
        limit,
        before_id: parsed.before,
        session_id: parsed.session,
        status,
        repository: parsed.repository.clone(),
        provider,
    })
}

pub(in super::super) fn operations_reconcile_error(detail: impl std::fmt::Display) -> UsageError {
    UsageError::Message(format!(
        "{detail}\noperations reconcile requires --operation and --reason, plus exactly one of --outcome <succeeded|failed> or --inspect-remote.\n{OPERATIONS_RECONCILE_USAGE}"
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OperationIdentifier {
    Coordinated(i64),
    Host(String),
}

pub(super) fn parse_operation_identifier(value: &str) -> Result<OperationIdentifier, String> {
    let host_id = value.strip_prefix("hostop:").unwrap_or(value);
    if host_id.len() == 32 && host_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(OperationIdentifier::Host(host_id.to_ascii_lowercase()));
    }
    if value.starts_with("hostop:") {
        return Err("host operation id must contain exactly 32 hexadecimal characters".into());
    }
    if value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .map(OperationIdentifier::Coordinated)
            .ok_or_else(|| "operation id must be a positive integer".into());
    }
    Err(
        "operation id must be a positive integer or a 32-character hexadecimal host operation id"
            .into(),
    )
}
