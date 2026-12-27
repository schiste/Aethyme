//! Refusals, tokens, scope and canonical encoding.

use super::*;

pub(super) fn invalid(s: &str) -> RestoreError {
    RestoreError::Invalid(s.into())
}

impl Scope {
    pub(super) fn validate(&self) -> Result<(), RestoreError> {
        if !token(&self.origin) || self.visibility != "local_project" || !token(&self.audience) {
            return Err(RestoreError::Binding);
        }
        Ok(())
    }
}

pub(super) fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

pub(super) fn canonical<T: Serialize>(value: &T) -> Result<Vec<u8>, RestoreError> {
    Ok(canonical_json::canonicalize(&serde_json::to_vec(value)?)?)
}
