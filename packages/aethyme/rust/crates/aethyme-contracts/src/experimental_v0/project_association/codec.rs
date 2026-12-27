//! The canonical association record.

use super::*;

impl ProjectAssociationDescriptor {
    pub fn to_record(&self) -> (Vec<u8>, RecordId) {
        let bytes = self.canonical_bytes();
        let record = Record::decode(&bytes, &[&PROJECT_ASSOCIATION_SCHEMA])
            .expect("validated association produces a valid record");
        (bytes, record.id())
    }

    pub(super) fn canonical_bytes(&self) -> Vec<u8> {
        Value::Object(
            Object::new(vec![
                ("schema".into(), text(PROJECT_ASSOCIATION_SCHEMA_NAME)),
                (
                    "requires".into(),
                    Value::Array(vec![text(PROJECT_ASSOCIATION_PROPOSAL_NONCE_CAPABILITY)]),
                ),
                ("local_project_key".into(), text(&self.local_project_key)),
                ("peer_project_key".into(), text(&self.peer_project_key)),
                (
                    "local_project_id".into(),
                    text(self.local_project_id.as_str()),
                ),
                (
                    "peer_project_id".into(),
                    text(self.peer_project_id.as_str()),
                ),
                (
                    "local_descriptor_record_id".into(),
                    text(self.local_descriptor_record_id.as_str()),
                ),
                (
                    "peer_descriptor_record_id".into(),
                    text(self.peer_descriptor_record_id.as_str()),
                ),
                (
                    "local_anchor_snapshot".into(),
                    text(self.local_anchor_snapshot.as_str()),
                ),
                (
                    "peer_anchor_snapshot".into(),
                    text(self.peer_anchor_snapshot.as_str()),
                ),
                ("proposal_nonce".into(), text(self.proposal_nonce.as_str())),
            ])
            .expect("association fields are distinct"),
        )
        .to_canonical_bytes()
    }

    pub fn from_record(input: &[u8]) -> Result<(Self, RecordId), ProjectAssociationError> {
        if input.len() > MAX_PROJECT_ASSOCIATION_BYTES {
            return Err(ProjectAssociationError::TooLarge);
        }
        let value = canonical_json::parse(input)?;
        if value.to_canonical_bytes() != input {
            return Err(ProjectAssociationError::NonCanonical);
        }
        let Value::Object(raw) = value else {
            return Err(ProjectAssociationError::NotAnObject);
        };
        const ALLOWED: &[&str] = &[
            "schema",
            "requires",
            "local_project_key",
            "peer_project_key",
            "local_project_id",
            "peer_project_id",
            "local_descriptor_record_id",
            "peer_descriptor_record_id",
            "local_anchor_snapshot",
            "peer_anchor_snapshot",
            "proposal_nonce",
        ];
        if raw.iter().any(|(name, _)| !ALLOWED.contains(&name)) {
            return Err(ProjectAssociationError::UnknownField);
        }
        let record = Record::decode(input, &[&PROJECT_ASSOCIATION_SCHEMA])?;
        let value = |name: &'static str| -> Result<&str, ProjectAssociationError> {
            match record.get(name) {
                Some(Value::String(value)) => Ok(value),
                _ => Err(ProjectAssociationError::InvalidField(name)),
            }
        };
        let descriptor = Self::new(
            value("local_project_key")?,
            value("peer_project_key")?,
            ProjectId::parse(value("local_project_id")?)?,
            ProjectId::parse(value("peer_project_id")?)?,
            RecordId::parse(value("local_descriptor_record_id")?)?,
            RecordId::parse(value("peer_descriptor_record_id")?)?,
            SourceSnapshotId::parse(value("local_anchor_snapshot")?)
                .map_err(|_| ProjectAssociationError::InvalidField("local_anchor_snapshot"))?,
            SourceSnapshotId::parse(value("peer_anchor_snapshot")?)
                .map_err(|_| ProjectAssociationError::InvalidField("peer_anchor_snapshot"))?,
            ProjectAssociationNonce::parse(value("proposal_nonce")?)?,
        )?;
        if descriptor.canonical_bytes() != input {
            return Err(ProjectAssociationError::NonCanonical);
        }
        Ok((descriptor, record.id()))
    }
}

fn text(value: &str) -> Value {
    Value::String(value.into())
}
