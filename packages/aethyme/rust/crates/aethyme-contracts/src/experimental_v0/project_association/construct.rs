//! Validated construction of an association.

use super::*;

impl ProjectAssociationDescriptor {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        local_project_key: impl Into<String>,
        peer_project_key: impl Into<String>,
        local_project_id: ProjectId,
        peer_project_id: ProjectId,
        local_descriptor_record_id: RecordId,
        peer_descriptor_record_id: RecordId,
        local_anchor_snapshot: SourceSnapshotId,
        peer_anchor_snapshot: SourceSnapshotId,
        proposal_nonce: ProjectAssociationNonce,
    ) -> Result<Self, ProjectAssociationError> {
        let local_project_key = local_project_key.into();
        let peer_project_key = peer_project_key.into();
        validate_project_key(&local_project_key, "local_project_key")?;
        validate_project_key(&peer_project_key, "peer_project_key")?;
        if local_project_key == peer_project_key {
            return Err(ProjectAssociationError::SameStore);
        }
        if local_project_id == peer_project_id {
            return Err(ProjectAssociationError::SameProjectId);
        }
        if local_descriptor_record_id == peer_descriptor_record_id {
            return Err(ProjectAssociationError::SameDescriptor);
        }
        let association = Self {
            local_project_key,
            peer_project_key,
            local_project_id,
            peer_project_id,
            local_descriptor_record_id,
            peer_descriptor_record_id,
            local_anchor_snapshot,
            peer_anchor_snapshot,
            proposal_nonce,
        };
        if association.canonical_bytes().len() > MAX_PROJECT_ASSOCIATION_BYTES {
            return Err(ProjectAssociationError::TooLarge);
        }
        Ok(association)
    }
}

fn validate_project_key(value: &str, field: &'static str) -> Result<(), ProjectAssociationError> {
    let bytes = value.as_bytes();
    if bytes.is_empty()
        || bytes.len() > MAX_PROJECT_KEY_BYTES
        || bytes[0] == b'-'
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
    {
        Err(ProjectAssociationError::InvalidField(field))
    } else {
        Ok(())
    }
}
