//! Validating operator-supplied identifiers.

use super::*;

pub(crate) fn invalid(reason: impl Into<String>) -> crate::BrokerError {
    crate::BrokerError::InvalidBaseFailureIncident(reason.into())
}

pub(crate) fn normalize_test_ids(ids: &[String]) -> Result<Vec<String>, crate::BrokerError> {
    if ids.is_empty() || ids.len() > 64 {
        return Err(invalid("supply 1..=64 failing test identifiers"));
    }
    let mut ids = ids.to_vec();
    for id in &ids {
        if id.is_empty() || id.len() > 200 || id.trim() != id || id.chars().any(char::is_control) {
            return Err(invalid(
                "test identifiers must be 1..=200 bytes without surrounding whitespace or control characters",
            ));
        }
    }
    ids.sort();
    ids.dedup();
    Ok(ids)
}
