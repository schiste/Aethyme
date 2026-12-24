//! Commit ids, object digests and their parsing.

use super::*;

impl CommitOid {
    pub fn parse(text: &str) -> Result<Self, ArchiveError> {
        if is_lower_hex(text, &[40, 64]) {
            Ok(Self(text.to_string()))
        } else {
            Err(ArchiveError::NotAnObjectId {
                text: text.to_string(),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl ObjectDigest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}
