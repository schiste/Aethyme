//! JSON output and usage errors.

use super::*;

/// Print one JSON value, pretty.
pub(in super::super) fn print_json(value: &serde_json::Value) -> Result<(), UsageError> {
    out!(
        "{}",
        serde_json::to_string_pretty(value).map_err(|e| UsageError::Message(e.to_string()))?
    );
    Ok(())
}

pub(in super::super) fn to_usage<E: std::fmt::Display>(error: E) -> UsageError {
    UsageError::Message(error.to_string())
}
