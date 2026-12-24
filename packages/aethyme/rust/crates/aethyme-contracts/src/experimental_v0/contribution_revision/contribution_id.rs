//! The logical contribution identity.

use super::*;

impl ContributionId {
    pub fn parse(value: &str) -> Result<Self, ContributionRevisionError> {
        let encoded = value.strip_prefix("contrib:").unwrap_or_default();
        let valid = encoded.len() == 26
            && encoded
                .bytes()
                .all(|byte| contribution_base32_value(byte).is_some())
            && encoded.as_bytes().last().is_some_and(|last| {
                contribution_base32_value(*last).is_some_and(|value| value % 4 == 0)
            });
        if valid {
            Ok(Self(value.to_string()))
        } else {
            Err(ContributionRevisionError::InvalidContributionId(
                value.to_string(),
            ))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ContributionId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub(super) fn contribution_base32_value(byte: u8) -> Option<u8> {
    match byte {
        b'a'..=b'z' => Some(byte - b'a'),
        b'2'..=b'7' => Some(byte - b'2' + 26),
        _ => None,
    }
}
