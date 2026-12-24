//! Immutable, experimental contribution revisions (plan §5.2–5.4, D10).
//!
//! A revision is a content-addressed value over one exact project binding,
//! contribution lineage, source transition, and optional decision brief.
//! Replacing only the brief therefore creates a different revision ID. The
//! record carries no authority claim; project/file mapping is advisory.

use super::canonical_json::{self, Object, Value};
use super::project_identity::{FileId, IdentityRelation, ProjectId};
use super::record::{FieldKind, FieldSpec, Record, RecordError, RecordId, RecordSchema};
use super::source_snapshot::{EntryKind, SourceEntry, SourceSnapshot, SourceSnapshotId};
use data_encoding::HEXLOWER;

mod brief_reference;
mod change_fields;
mod changes;
mod construct;
mod content;
mod contribution_id;
mod decode;
mod encode;
mod lineage;

use brief_reference::validate_brief_digest;
use change_fields::{object_ids, object_state, object_string};
use changes::validate_changes;
#[cfg(test)]
use construct::bounded_record_id_array_size;
#[cfg(test)]
use contribution_id::contribution_base32_value;
#[cfg(test)]
use decode::optional_string;
#[cfg(test)]
use decode::required_string;

pub const CONTRIBUTION_REVISION_SCHEMA_NAME: &str = "aethyme.contribution-revision/experimental-v0";

pub const MAX_CONTRIBUTION_REVISION_BYTES: usize = canonical_json::MAX_DOCUMENT_BYTES;

pub const MAX_REVISION_ARRAY_ENTRIES: usize = canonical_json::MAX_CONTAINER_ENTRIES;

pub const MAX_REVISION_CHANGES: usize = MAX_REVISION_ARRAY_ENTRIES;

const fn field(name: &'static str, required: bool, kind: FieldKind) -> FieldSpec {
    FieldSpec {
        name,
        required,
        kind,
        capability: None,
    }
}

/// Random identity for one logical submitted intent. This is deliberately
/// distinct from the digest RecordId of any immutable revision.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContributionId(String);

/// Exact immutable payload for one revision of a logical contribution.
pub static CONTRIBUTION_REVISION_SCHEMA: RecordSchema = RecordSchema {
    name: CONTRIBUTION_REVISION_SCHEMA_NAME,
    fields: &[
        field("project_id", true, FieldKind::String),
        field("contribution_id", true, FieldKind::String),
        field("capture_record_id", true, FieldKind::String),
        field("base", true, FieldKind::String),
        field("result", true, FieldKind::String),
        field("source_changes", true, FieldKind::Opaque),
        field("brief_record_id", false, FieldKind::String),
        field("brief_object_sha256", false, FieldKind::String),
        field("depends_on", true, FieldKind::StringSet),
    ],
    capabilities: &[],
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefReference {
    pub record_id: RecordId,
    /// Lowercase SHA-256 of the exact archive object bytes, without a prefix.
    pub object_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionRevision {
    project_id: ProjectId,
    contribution_id: ContributionId,
    capture_record_id: RecordId,
    base: SourceSnapshotId,
    result: SourceSnapshotId,
    source_changes: Vec<Value>,
    brief: Option<BriefReference>,
    depends_on: Vec<RecordId>,
}

#[derive(Debug, thiserror::Error)]
pub enum ContributionRevisionError {
    #[error("contribution revision exceeds the {MAX_CONTRIBUTION_REVISION_BYTES}-byte limit ({0})")]
    TooLarge(usize),
    #[error("contribution revision has more than {MAX_REVISION_CHANGES} source changes ({0})")]
    TooManyChanges(usize),
    #[error("contribution revision has more than {MAX_REVISION_ARRAY_ENTRIES} dependencies ({0})")]
    TooManyDependencies(usize),
    #[error(
        "a contribution source change has more than {MAX_REVISION_ARRAY_ENTRIES} file references ({0})"
    )]
    TooManyReferences(usize),
    #[error("contribution revision must be a JSON object")]
    NotAnObject,
    #[error("contribution revision contains unknown field {0:?}")]
    UnknownField(String),
    #[error("contribution revision field {0} has the wrong type")]
    WrongFieldType(&'static str),
    #[error("contribution revision has an invalid or incomplete brief reference")]
    IncompleteBriefReference,
    #[error("brief object digest must be 64 lowercase hex characters")]
    InvalidBriefDigest,
    #[error("contribution revision has duplicate dependency IDs")]
    DuplicateDependency,
    #[error("invalid logical contribution ID {0:?}; expected contrib:<random 128-bit base32>")]
    InvalidContributionId(String),
    #[error("contribution revision has an invalid source change")]
    InvalidSourceChange,
    #[error("contribution revision changes must be in strict raw-byte path order")]
    NonCanonicalChangeOrder,
    #[error("contribution revision bytes are not canonical for this profile")]
    NonCanonicalRecord,
    #[error("record error: {0}")]
    Record(#[from] RecordError),
    #[error("project/file identity error: {0}")]
    Project(#[from] super::project_identity::ProjectIdentityError),
    #[error("source snapshot error: {0}")]
    Snapshot(#[from] super::source_snapshot::SourceSnapshotError),
    #[error("canonical JSON error: {0}")]
    Canonical(#[from] canonical_json::CanonicalJsonError),
}

#[cfg(test)]
mod tests;
