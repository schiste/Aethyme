//! The file lineage identity.

use super::*;

impl FileId {
    pub fn parse(value: &str) -> Result<Self, ProjectIdentityError> {
        let digest = value.strip_prefix("file:").unwrap_or_default();
        if super::digest::is_canonical(digest) {
            Ok(Self(value.to_string()))
        } else {
            Err(ProjectIdentityError::InvalidFileId(value.to_string()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for FileId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}
