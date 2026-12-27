//! Refusals, ids and tokens.

use super::*;

pub(super) fn invalid(s: &str) -> GenerationError {
    GenerationError::Invalid(s.into())
}

pub(super) fn id(s: &str) -> Result<RecordId, GenerationError> {
    RecordId::parse(s).map_err(|_| invalid("record identity"))
}

pub(super) fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}
