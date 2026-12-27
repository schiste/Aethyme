//! The digest identity of a record.

use super::*;

impl RecordId {
    /// Parse an encoded ID; only the exact canonical form is accepted.
    pub fn parse(encoded: &str) -> Result<Self, RecordError> {
        if digest::is_canonical(encoded) {
            Ok(Self(encoded.to_string()))
        } else {
            Err(RecordError::MalformedId {
                encoded: encoded.to_string(),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RecordId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
