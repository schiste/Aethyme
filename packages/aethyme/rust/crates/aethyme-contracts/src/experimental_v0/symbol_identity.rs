//! Experimental, advisory symbol references and exact observation bindings
//! (plan §6.12, D39, T66). Existing graph IDs remain opaque and unchanged.
//!
//! Producer-local symbols are scoped by producer and document. External
//! package symbols retain package, version and producer data. Unknown scope
//! kinds remain readable but cannot participate in a mapping. A mapping is
//! only a claim until the broker adapter resolves its exact canonical binding,
//! observations and two independent origin records.

use super::canonical_json::{self, Object, Value};
use super::project_identity::{ProjectId, ProjectIdentityError};
use super::record::{
    FieldKind, FieldSpec, Record, RecordError, RecordId, RecordSchema, StateReading,
};
use super::source_snapshot::{EntryKind, SourceEntry, SourceSnapshot, SourceSnapshotId};

mod decode;
mod fields;
mod scope;
mod validate;

pub use decode::{decode_symbol_identity_record, symbol_scope_kind};
use fields::{project_id, record_id, required_text, source_id};
use scope::validate_scope;
use validate::validate_record;

pub const SYMBOL_REF_SCHEMA_NAME: &str = "aethyme.symbol-ref/experimental-v0";

pub const OBSERVED_SYMBOL_REVISION_SCHEMA_NAME: &str =
    "aethyme.observed-symbol-revision/experimental-v0";

pub const SYMBOL_ORIGIN_EVIDENCE_SCHEMA_NAME: &str =
    "aethyme.symbol-origin-evidence/experimental-v0";

pub const EXPLICIT_SYMBOL_MAPPING_EVIDENCE_SCHEMA_NAME: &str =
    "aethyme.explicit-symbol-mapping-evidence/experimental-v0";

pub const SYMBOL_MAPPING_CLAIM_SCHEMA_NAME: &str = "aethyme.symbol-mapping-claim/experimental-v0";

pub const SYMBOL_MAPPING_AUTHORITY: &str = "advisory_symbol_mapping";

/// Symbol records are deliberately much smaller than the general record
/// profile so an adapter cannot be made to allocate a large opaque payload.
pub const MAX_SYMBOL_RECORD_BYTES: usize = 16 * 1024;

pub const MAX_SYMBOL_TEXT_BYTES: usize = 2048;

const CLAIM_STATES: &[&str] = &["proposed", "unknown"];

const fn field(name: &'static str, required: bool, kind: FieldKind) -> FieldSpec {
    FieldSpec {
        name,
        required,
        kind,
        capability: None,
    }
}

pub static SYMBOL_REF_SCHEMA: RecordSchema = RecordSchema {
    name: SYMBOL_REF_SCHEMA_NAME,
    fields: &[
        field("project_id", true, FieldKind::String),
        field("clone_id", true, FieldKind::String),
        field("scope", true, FieldKind::Opaque),
    ],
    capabilities: &[],
};

pub static OBSERVED_SYMBOL_REVISION_SCHEMA: RecordSchema = RecordSchema {
    name: OBSERVED_SYMBOL_REVISION_SCHEMA_NAME,
    fields: &[
        field("symbol_ref", true, FieldKind::String),
        field("source_snapshot", true, FieldKind::String),
        field("profile", true, FieldKind::String),
        field("fact_revision", true, FieldKind::String),
        field("origin_record", true, FieldKind::String),
    ],
    capabilities: &[],
};

pub static SYMBOL_ORIGIN_EVIDENCE_SCHEMA: RecordSchema = RecordSchema {
    name: SYMBOL_ORIGIN_EVIDENCE_SCHEMA_NAME,
    fields: &[
        field("authority", true, FieldKind::String),
        field("project_id", true, FieldKind::String),
        field("clone_id", true, FieldKind::String),
        field("symbol_ref", true, FieldKind::String),
        field("source_snapshot", true, FieldKind::String),
        field("profile", true, FieldKind::String),
        field("fact_revision", true, FieldKind::String),
        field("origin_namespace", true, FieldKind::String),
    ],
    capabilities: &[],
};

pub static EXPLICIT_SYMBOL_MAPPING_EVIDENCE_SCHEMA: RecordSchema = RecordSchema {
    name: EXPLICIT_SYMBOL_MAPPING_EVIDENCE_SCHEMA_NAME,
    fields: &[
        field("authority", true, FieldKind::String),
        field("association_record_id", true, FieldKind::String),
        field("left_project_id", true, FieldKind::String),
        field("right_project_id", true, FieldKind::String),
        field("left_clone_id", true, FieldKind::String),
        field("right_clone_id", true, FieldKind::String),
        field("left_source_snapshot", true, FieldKind::String),
        field("right_source_snapshot", true, FieldKind::String),
        field("profile", true, FieldKind::String),
        field("left_symbol_ref", true, FieldKind::String),
        field("right_symbol_ref", true, FieldKind::String),
        field("left_observation", true, FieldKind::String),
        field("right_observation", true, FieldKind::String),
        field("left_origin", true, FieldKind::String),
        field("right_origin", true, FieldKind::String),
    ],
    capabilities: &[],
};

pub static SYMBOL_MAPPING_CLAIM_SCHEMA: RecordSchema = RecordSchema {
    name: SYMBOL_MAPPING_CLAIM_SCHEMA_NAME,
    fields: &[
        field("authority", true, FieldKind::String),
        field("binding", true, FieldKind::String),
        field("evidence", true, FieldKind::StringSet),
        field("left_observation", true, FieldKind::String),
        field("right_observation", true, FieldKind::String),
        field("state", true, FieldKind::State(CLAIM_STATES)),
    ],
    capabilities: &[],
};

pub static SYMBOL_IDENTITY_SCHEMAS: [&RecordSchema; 5] = [
    &SYMBOL_REF_SCHEMA,
    &OBSERVED_SYMBOL_REVISION_SCHEMA,
    &SYMBOL_ORIGIN_EVIDENCE_SCHEMA,
    &EXPLICIT_SYMBOL_MAPPING_EVIDENCE_SCHEMA,
    &SYMBOL_MAPPING_CLAIM_SCHEMA,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolScopeKind {
    EngineNode,
    ProducerLocal,
    ExternalPackage,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SymbolIdentityError {
    #[error("symbol record is larger than {MAX_SYMBOL_RECORD_BYTES} bytes")]
    TooLarge,
    #[error("symbol record is not canonical JSON")]
    NonCanonical,
    #[error("symbol record field {0:?} is malformed or out of scope")]
    InvalidField(&'static str),
    #[error(transparent)]
    Record(#[from] RecordError),
    #[error(transparent)]
    Project(#[from] ProjectIdentityError),
}

impl SymbolIdentityError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::NonCanonical => "non_canonical",
            Self::InvalidField(_) => "invalid_field",
            Self::Record(error) => error.code(),
            Self::Project(_) => "invalid_project_id",
        }
    }
}

#[cfg(test)]
mod tests;
