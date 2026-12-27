//! The logical project identity.

use super::*;

impl ProjectId {
    pub fn parse(value: &str) -> Result<Self, ProjectIdentityError> {
        let encoded = value.strip_prefix("proj:").unwrap_or_default();
        let valid = encoded.len() == 26
            && encoded.bytes().all(|byte| base32_value(byte).is_some())
            // 128 bits occupy 26 unpadded base32 symbols; the final symbol
            // carries only two payload bits and must have three zero bits.
            && encoded.as_bytes().last().is_some_and(|last| {
                base32_value(*last).is_some_and(|value| value % 4 == 0)
            });
        if valid {
            Ok(Self(value.to_string()))
        } else {
            Err(ProjectIdentityError::InvalidProjectId(value.to_string()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ProjectId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub(super) fn base32_value(byte: u8) -> Option<u8> {
    match byte {
        b'a'..=b'z' => Some(byte - b'a'),
        b'2'..=b'7' => Some(byte - b'2' + 26),
        _ => None,
    }
}
