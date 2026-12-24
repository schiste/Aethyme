//! The encoded snapshot identity.

use super::*;

impl SourceSnapshotId {
    /// Parse an encoded ID. Only the exact canonical form is accepted:
    /// uppercase hex, other algorithms or other lengths are refused rather
    /// than normalized.
    pub fn parse(encoded: &str) -> Result<Self, SourceSnapshotError> {
        if digest::is_canonical(encoded) {
            Ok(Self(encoded.to_string()))
        } else {
            Err(SourceSnapshotError::MalformedId {
                encoded: encoded.to_string(),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SourceSnapshotId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
