//! Parsing the selectors of exec status.

use super::*;

fn exec_status_usage_error() -> UsageError {
    exec_status_usage_error_with_detail(None)
}

fn exec_status_usage_error_with_detail(detail: Option<&str>) -> UsageError {
    let message = detail.map_or_else(
        || EXEC_STATUS_USAGE.to_string(),
        |detail| format!("{EXEC_STATUS_USAGE}\n{detail}"),
    );
    UsageError::Exit {
        message,
        code: crate::exit_status::USAGE,
    }
}

pub(in super::super) struct ExecStatusRequest {
    pub(super) session: i64,
    pub(super) receipt: Option<String>,
    pub(super) limit: u32,
}

/// Parse and validate all exec-status selectors before the command can open
/// broker storage. The handler receives only this validated request.
pub(in super::super) fn validated_exec_status_request(
    parsed: &Parsed,
) -> Result<ExecStatusRequest, UsageError> {
    let Some(session) = parsed.session else {
        return Err(exec_status_usage_error());
    };
    if !parsed.positional.is_empty()
        || !parsed.exec_command.is_empty()
        || (parsed.exec_receipt.is_some() && parsed.limit.is_some())
    {
        return Err(exec_status_usage_error());
    }
    if parsed.exec_receipt.as_ref().is_some_and(|receipt| {
        receipt.len() != 32 || !receipt.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) {
        return Err(exec_status_usage_error_with_detail(Some(
            "--receipt must be a 32-character hexadecimal receipt id",
        )));
    }
    if parsed
        .limit
        .is_some_and(|limit| !(1..=100).contains(&limit))
    {
        return Err(exec_status_usage_error_with_detail(Some(
            "--limit must be between 1 and 100",
        )));
    }
    Ok(ExecStatusRequest {
        session,
        receipt: parsed.exec_receipt.clone(),
        limit: parsed.limit.unwrap_or(20),
    })
}
