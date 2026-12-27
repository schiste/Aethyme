//! Experimental local project and file identity records (plan §5.2–5.4, D10).
//!
//! A descriptor is a proposal until a broker validates its committed config
//! pointer and a local operator confirms its digest. These portable values do
//! not grant capture, budget, execution, review, or acceptance authority.

use super::canonical_json::{self, Object, Value};
use super::digest;
use super::record::{FieldKind, FieldSpec, Record, RecordError, RecordId, RecordSchema};
use super::source_snapshot::{
    EntryKind, SourceEntry, SourceSnapshot, SourceSnapshotError, SourceSnapshotId,
};
use data_encoding::HEXLOWER;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

mod advance;
mod conflicts;
mod descriptor_access;
mod descriptor_decode;
mod descriptor_encode;
mod descriptor_state;
mod descriptor_validate;
mod enroll;
mod file_change;
mod file_id;
mod file_id_derivation;
mod identity_state;
mod project_id;
mod transition;
mod transition_result;

pub use advance::advance_file_identities;
#[cfg(test)]
use advance::validate_proposal_id;
pub use conflicts::validate_file_proposals;
#[cfg(test)]
use descriptor_decode::required_string;
use descriptor_encode::{descriptor_file_value, descriptor_value};
use descriptor_validate::validate_commit;
use file_change::change_sort_path;
#[cfg(test)]
use project_id::base32_value;

pub const PROJECT_DESCRIPTOR_SCHEMA_NAME: &str = "aethyme.project-descriptor/experimental-v0";

pub const PROJECT_DESCRIPTOR_PATH: &str = ".aethyme/project-descriptor.json";

pub const PROJECT_POLICY_PATH: &str = ".aethyme/config.toml";

pub const MAX_DESCRIPTOR_BYTES: usize = canonical_json::MAX_DOCUMENT_BYTES;

pub const MAX_DESCRIPTOR_FILES: usize = canonical_json::MAX_CONTAINER_ENTRIES;

const FILE_ID_DOMAIN: &[u8] = b"aethyme file identity v0\0";

const PROPOSAL_FILE_ID_DOMAIN: &[u8] = b"aethyme proposed file identity v0\0";

const fn field(name: &'static str, kind: FieldKind) -> FieldSpec {
    FieldSpec {
        name,
        required: true,
        kind,
        capability: None,
    }
}

pub static PROJECT_DESCRIPTOR_SCHEMA: RecordSchema = RecordSchema {
    name: PROJECT_DESCRIPTOR_SCHEMA_NAME,
    fields: &[
        field("project_id", FieldKind::String),
        field("anchor_commit", FieldKind::String),
        field("anchor_snapshot", FieldKind::String),
        field("source_binding", FieldKind::String),
        field("policy_location", FieldKind::String),
        field("acceptance_target", FieldKind::String),
        field("visibility_boundary", FieldKind::String),
        field("files", FieldKind::Opaque),
    ],
    capabilities: &[],
};

/// Logical identity for a project. It is distinct from the local ProjectKey
/// used to name a host-side collaboration store.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProjectId(String);

/// Stable identity for one file lineage. File identity says nothing about
/// semantic compatibility or whether two changes can be composed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolledFile {
    pub path: Vec<u8>,
    pub kind: EntryKind,
    pub content_sha256: [u8; 32],
    pub file_id: FileId,
}

/// An experimental, local-only project descriptor anchored to an explicit
/// committed source snapshot. It deliberately names no acceptance authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDescriptor {
    project_id: ProjectId,
    anchor_commit: String,
    anchor_snapshot: SourceSnapshotId,
    files: Vec<EnrolledFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileState {
    pub path: Vec<u8>,
    pub kind: EntryKind,
    pub content_sha256: [u8; 32],
    pub file_id: FileId,
}

/// Opaque FileId map tied to one logical project and one exact snapshot.
/// Only a descriptor or a validated transition can create this value, so a
/// caller cannot attach an arbitrary map to a chosen ProjectId.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFileIdentityState {
    project_id: ProjectId,
    snapshot: SourceSnapshotId,
    files: BTreeMap<Vec<u8>, FileState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityRelation {
    SamePath,
    ExplicitRename,
    ExplicitCopy,
    ExplicitSplit,
    New,
    Removed,
    UncertainRename,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub before: Option<FileState>,
    pub after: Option<FileState>,
    pub relation: IdentityRelation,
    pub derived_from: Vec<FileId>,
    pub possible_sources: Vec<FileId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOperation {
    Rename { from: Vec<u8>, to: Vec<u8> },
    Copy { from: Vec<u8>, to: Vec<u8> },
    Split { from: Vec<u8>, to: Vec<Vec<u8>> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIdentityTransition {
    project_id: ProjectId,
    proposal_id: String,
    base: SourceSnapshotId,
    result: SourceSnapshotId,
    result_files: Vec<FileState>,
    changes: Vec<FileChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileNamespaceConflictKind {
    CompetingPath,
    IncompatibleNamespace,
    DuplicateProposal,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("file identity proposals are incompatible ({kind:?}) at path {}: {}", HEXLOWER.encode(path), proposal_ids.join(", "))]
pub struct FileNamespaceConflict {
    pub path: Vec<u8>,
    pub proposal_ids: Vec<String>,
    pub kind: FileNamespaceConflictKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProjectIdentityError {
    #[error("invalid logical project ID {0:?}")]
    InvalidProjectId(String),
    #[error("invalid FileId {0:?}")]
    InvalidFileId(String),
    #[error("invalid anchor commit {0:?}; expected a full lowercase Git object ID")]
    InvalidCommit(String),
    #[error("descriptor is {bytes} bytes; the profile limit is {MAX_DESCRIPTOR_BYTES}")]
    DescriptorTooLarge { bytes: usize },
    #[error("descriptor contains {count} files; the profile limit is {MAX_DESCRIPTOR_FILES}")]
    TooManyFiles { count: usize },
    #[error("descriptor must be a JSON object")]
    NotAnObject,
    #[error("descriptor contains unknown field {0:?}")]
    UnknownField(String),
    #[error("descriptor extensions are unsupported by this closed experimental profile")]
    ExtensionsUnsupported,
    #[error("descriptor field {0} has the wrong type")]
    WrongFieldType(&'static str),
    #[error("descriptor file entry is not an object")]
    WrongFileEntry,
    #[error("descriptor file entry contains unknown field {0:?}")]
    UnknownFileField(String),
    #[error("descriptor files must be in strict raw-byte path order")]
    NonCanonicalFileOrder,
    #[error("base FileId map does not exactly cover the base source snapshot")]
    BaseIdentitySetMismatch,
    #[error("FileId state belongs to a different project than the requested transition")]
    ForeignProjectState,
    #[error("FileId state does not describe the exact supplied base snapshot")]
    BaseIdentitySnapshotMismatch,
    #[error("base source snapshot assigns one FileId to more than one path")]
    DuplicateBaseFileId,
    #[error("invalid descriptor file entry: {0}")]
    InvalidFileEntry(String),
    #[error("descriptor has duplicate FileId {0}")]
    DuplicateFileId(String),
    #[error("descriptor has an invalid source, policy, target, or visibility boundary")]
    InvalidDescriptorBoundary,
    #[error("anchor snapshot mismatch: expected {expected}, found {actual}")]
    AnchorSnapshotMismatch { expected: String, actual: String },
    #[error("anchor commit mismatch: expected {expected}, found {actual}")]
    AnchorCommitMismatch { expected: String, actual: String },
    #[error("base snapshot has no FileId for path hex {0}")]
    UnknownBasePath(String),
    #[error("invalid file operation: {0}")]
    InvalidOperation(String),
    #[error("proposal ID must be 1–128 ASCII letters, digits, '.', '_', ':' or '-'")]
    InvalidProposalId,
    #[error("record error: {0}")]
    Record(#[from] RecordError),
    #[error("source snapshot error: {0}")]
    Snapshot(#[from] SourceSnapshotError),
    #[error("canonical JSON error: {0}")]
    Canonical(#[from] canonical_json::CanonicalJsonError),
    #[error("invalid anchor snapshot: {0}")]
    InvalidAnchor(String),
}

fn text(value: &str) -> Value {
    Value::String(value.to_string())
}

#[cfg(test)]
mod tests;
