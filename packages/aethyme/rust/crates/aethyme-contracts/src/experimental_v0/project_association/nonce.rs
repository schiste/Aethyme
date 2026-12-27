//! The proposal nonce.

use super::*;

impl ProjectAssociationNonce {
    pub fn parse(value: impl Into<String>) -> Result<Self, ProjectAssociationError> {
        let value = value.into();
        let Some(hex) = value.strip_prefix("sha256:") else {
            return Err(ProjectAssociationError::InvalidProposalNonce);
        };
        if hex.len() != PROPOSAL_NONCE_HEX_BYTES
            || !hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(ProjectAssociationError::InvalidProposalNonce);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl ProjectAssociationDescriptor {
    pub fn proposal_nonce(&self) -> &ProjectAssociationNonce {
        &self.proposal_nonce
    }
}
