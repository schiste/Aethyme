//! Explicit, experimental association between two independently enrolled projects.

use super::canonical_json::{self, Object, Value};
use super::project_identity::{ProjectId, ProjectIdentityError};
use super::record::{FieldKind, FieldSpec, Record, RecordError, RecordId, RecordSchema};
use super::source_snapshot::SourceSnapshotId;
use thiserror::Error;

mod bindings;
mod codec;
mod construct;
mod nonce;
mod projects;

pub const PROJECT_ASSOCIATION_SCHEMA_NAME: &str = "aethyme.project-association/experimental-v0";

pub const PROJECT_ASSOCIATION_PATH: &str = ".aethyme/project-association.json";

pub const PROJECT_ASSOCIATION_PROPOSAL_NONCE_CAPABILITY: &str =
    "project-association-proposal-nonce-v1";

pub const MAX_PROJECT_ASSOCIATION_BYTES: usize = 16 * 1024;

const MAX_PROJECT_KEY_BYTES: usize = 64;

const PROPOSAL_NONCE_HEX_BYTES: usize = 64;

const fn field(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        required: true,
        kind: FieldKind::String,
        capability: None,
    }
}

const fn proposal_nonce_field() -> FieldSpec {
    FieldSpec {
        name: "proposal_nonce",
        required: true,
        kind: FieldKind::String,
        capability: Some(PROJECT_ASSOCIATION_PROPOSAL_NONCE_CAPABILITY),
    }
}

pub static PROJECT_ASSOCIATION_SCHEMA: RecordSchema = RecordSchema {
    name: PROJECT_ASSOCIATION_SCHEMA_NAME,
    fields: &[
        field("local_project_key"),
        field("peer_project_key"),
        field("local_project_id"),
        field("peer_project_id"),
        field("local_descriptor_record_id"),
        field("peer_descriptor_record_id"),
        field("local_anchor_snapshot"),
        field("peer_anchor_snapshot"),
        proposal_nonce_field(),
    ],
    capabilities: &[PROJECT_ASSOCIATION_PROPOSAL_NONCE_CAPABILITY],
};

/// A bounded, non-secret value that gives each explicit proposal fresh record
/// identity. It is not proof, authority, or an approval token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectAssociationNonce(String);

/// A bounded proposal that names two independently approved local projects.
/// It does not itself establish authority; the broker must confirm the exact
/// record and revalidate each store's approved binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectAssociationDescriptor {
    local_project_key: String,
    peer_project_key: String,
    local_project_id: ProjectId,
    peer_project_id: ProjectId,
    local_descriptor_record_id: RecordId,
    peer_descriptor_record_id: RecordId,
    local_anchor_snapshot: SourceSnapshotId,
    peer_anchor_snapshot: SourceSnapshotId,
    proposal_nonce: ProjectAssociationNonce,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProjectAssociationError {
    #[error("project association exceeds {MAX_PROJECT_ASSOCIATION_BYTES} bytes")]
    TooLarge,
    #[error("project association is not canonical JSON")]
    NonCanonical,
    #[error("project association must be an object")]
    NotAnObject,
    #[error("project association contains an unsupported field")]
    UnknownField,
    #[error("project association field {0:?} is invalid")]
    InvalidField(&'static str),
    #[error("both association sides must use different local stores")]
    SameStore,
    #[error("both association sides must use different ProjectIds")]
    SameProjectId,
    #[error("both association sides must use different descriptor records")]
    SameDescriptor,
    #[error(
        "project association proposal nonce must be sha256 followed by 64 lowercase hex digits"
    )]
    InvalidProposalNonce,
    #[error(transparent)]
    Project(#[from] ProjectIdentityError),
    #[error(transparent)]
    Record(#[from] RecordError),
    #[error(transparent)]
    CanonicalJson(#[from] canonical_json::CanonicalJsonError),
}

impl ProjectAssociationError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::NonCanonical => "non_canonical",
            Self::NotAnObject => "not_an_object",
            Self::UnknownField => "unknown_field",
            Self::InvalidField(_) => "invalid_field",
            Self::SameStore => "same_store",
            Self::SameProjectId => "same_project_id",
            Self::SameDescriptor => "same_descriptor",
            Self::InvalidProposalNonce => "invalid_proposal_nonce",
            Self::Project(_) => "invalid_project_id",
            Self::Record(error) => error.code(),
            Self::CanonicalJson(error) => error.code(),
        }
    }
}

#[cfg(test)]
mod tests;
