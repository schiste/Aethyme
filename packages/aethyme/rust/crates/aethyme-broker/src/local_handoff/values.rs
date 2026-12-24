//! Refusals, time, tokens and ids.

use super::*;

pub(super) fn invalid(s: &str) -> HandoffError {
    HandoffError::Invalid(s.into())
}

pub(super) fn now() -> Result<i64, HandoffError> {
    let duration = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid("clock"))?;
    i64::try_from(duration.as_millis()).map_err(|_| invalid("clock overflow"))
}

pub(super) fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

pub(super) fn id(s: &str) -> Result<RecordId, HandoffError> {
    RecordId::parse(s).map_err(|_| invalid("record identity"))
}
