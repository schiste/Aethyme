//! The reference to a decision brief and its digest rule.

use super::*;

impl BriefReference {
    pub fn new(
        record_id: RecordId,
        object_sha256: impl AsRef<str>,
    ) -> Result<Self, ContributionRevisionError> {
        let object_sha256 = object_sha256.as_ref();
        validate_brief_digest(object_sha256)?;
        Ok(Self {
            record_id,
            object_sha256: object_sha256.to_string(),
        })
    }
}

pub(super) fn validate_brief_digest(value: &str) -> Result<(), ContributionRevisionError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ContributionRevisionError::InvalidBriefDigest);
    }
    Ok(())
}
