//! Checking tokens and identifiers.

use super::*;

pub(super) fn invalid(why: &str) -> ExchangeError {
    ExchangeError::Invalid(why.into())
}

pub(super) fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/@".contains(&b))
}

pub(super) fn record_id(s: &str) -> Result<(), ExchangeError> {
    RecordId::parse(s)
        .map(|_| ())
        .map_err(|_| invalid("record identity"))
}

pub(super) fn source_id(s: &str) -> Result<(), ExchangeError> {
    SourceSnapshotId::parse(s)
        .map(|_| ())
        .map_err(|_| invalid("source identity"))
}
