//! Versioned records: the envelope, digest and compatibility rules every v0
//! record shares (plan §5.3, §5.6, §6.19; #653).
//!
//! This module fixes how a record is decoded, identified and read by an older
//! or newer client. It does not define the concrete records (ContributionRevision,
//! receipts, …): their fields wait for E1 and for two real consumers (§5.1). A
//! consumer describes each record type with a [`RecordSchema`].
//!
//! ## Envelope
//!
//! A record is a JSON object in the [canonical profile](super::canonical_json)
//! with three reserved members:
//!
//! - `schema` (required): the record type and version, e.g.
//!   `aethyme.contribution-revision/experimental-v0`. A reader that does not
//!   know it refuses the record (`unsupported_schema`); there is no "closest
//!   version" fallback.
//! - `requires` (optional): a set of capability names. A writer lists every
//!   capability a reader must understand to interpret the record safely; a
//!   reader refuses a record requiring one it lacks (`unsupported_capability`).
//!   This is how a newer writer stops an older reader from acting on a record
//!   it would misread. An empty set is the same as an absent one.
//! - `extensions` (optional): an object a reader carries without interpreting.
//!   It is part of the digest, so it survives a round trip unchanged.
//!
//! ## Unknown fields are carried, so `requires` must be right
//!
//! A reader carries a top-level member its schema does not declare without
//! interpreting it: the record still decodes, and the member stays in the
//! canonical bytes and the ID, so nothing is lost when the record is passed on.
//! The cost is that an old reader cannot tell a harmless new field from one it
//! must understand. **`requires` is the only thing that tells it**, so a missing
//! entry means an old reader silently acts on a record it misreads.
//!
//! Records are written by agents, and an agent will not reliably remember to
//! fill `requires` by hand. So nobody should have to:
//!
//! - A schema declares, per field, the capability needed to interpret it
//!   ([`FieldSpec::capability`]). That is decided once, by whoever adds the
//!   field, in review.
//! - Writers take `requires` from [`RecordSchema::required_capabilities`] rather
//!   than from their input.
//! - Every reader that knows the field checks it: a record carrying a gated
//!   field without its capability in `requires` is refused
//!   (`undeclared_capability`), naming the field and the capability to add. A
//!   writer that bypassed the helper is therefore caught by the first current
//!   reader, not discovered later by an old one.
//!
//! A new *value* of an existing state field needs no capability: old readers
//! read it as [`StateReading::Unrecognized`], which never matches anything.
//!
//! ## Identity
//!
//! A record's ID is `sha256:` over `"aethyme record v0" NUL` followed by its
//! canonical bytes. Before hashing, set-valued fields are sorted (by UTF-16 code
//! units, like object keys) and refused if they repeat a member, so two encodings
//! of the same record always share an ID. Order-significant lists are arrays and
//! keep their order. A record never contains its own ID, a signature, a locator
//! or an observation time (§5.3); those live beside it.
//!
//! ## Missing never means positive
//!
//! A state field (`capture`, `acceptance`, …) is read through
//! [`Record::state`], which distinguishes a known value from `Unknown` (absent,
//! or explicitly `"unknown"`) and `Unrecognized` (a value from a newer writer).
//! An explicit `"unknown"` is dropped on decode, so it and an absent field are
//! one encoding with one ID.
//! Neither of the last two can be matched as `accepted`, `complete` or
//! `trusted`, so an old record or an old reader degrades to "unknown" and never
//! to a stronger claim (D18, D47, T85).

use super::canonical_json::{self, CanonicalJsonError, Object, Value, utf16_order};
use super::digest;

mod access;
mod decode;
mod record_id;
mod state;

#[cfg(test)]
use decode::string_of;

/// Domain-separation header hashed before a record's canonical bytes.
pub const RECORD_DOMAIN: &[u8] = b"aethyme record v0\0";

/// Longest accepted decimal string: enough for any unsigned 256-bit value.
pub const MAX_DECIMAL_DIGITS: usize = 78;

/// The reserved envelope members, which no schema may redeclare.
pub const RESERVED_FIELDS: [&str; 3] = ["schema", "requires", "extensions"];

/// The value `"unknown"`, valid in every state field.
pub const UNKNOWN_STATE: &str = "unknown";

/// What one reader knows about one record type and version.
#[derive(Debug)]
pub struct RecordSchema {
    /// The exact `schema` value, e.g. `aethyme.example/experimental-v0`.
    pub name: &'static str,
    pub fields: &'static [FieldSpec],
    /// Capabilities this reader understands for this schema.
    pub capabilities: &'static [&'static str],
}

impl RecordSchema {
    fn field(&self, name: &str) -> Option<&FieldSpec> {
        self.fields.iter().find(|field| field.name == name)
    }

    /// The `requires` set a writer must emit for a record with these members:
    /// the capabilities of every gated field present, in canonical order.
    /// Writers use this instead of filling `requires` themselves.
    pub fn required_capabilities<'a>(
        &self,
        members: impl IntoIterator<Item = &'a str>,
    ) -> Vec<&'static str> {
        let mut capabilities: Vec<&'static str> = members
            .into_iter()
            .filter_map(|name| self.field(name).and_then(|field| field.capability))
            .collect();
        capabilities.sort_by(|a, b| utf16_order(a, b));
        capabilities.dedup();
        capabilities
    }
}

#[derive(Debug)]
pub struct FieldSpec {
    pub name: &'static str,
    pub required: bool,
    pub kind: FieldKind,
    /// The capability a reader must support to interpret this field safely,
    /// or `None` when a reader that ignores it cannot be misled (a note, a
    /// diagnostic). Whenever the field is present, the record's `requires`
    /// must list this capability; see the module docs.
    pub capability: Option<&'static str>,
}

#[derive(Debug)]
pub enum FieldKind {
    Boolean,
    /// An integer within the profile's safe range.
    Integer,
    String,
    /// A non-negative integer as a decimal string with no leading zeros, for
    /// counters and quantities beyond the safe integer range.
    DecimalString,
    /// A set of strings: order-insensitive, sorted before hashing, no repeats.
    StringSet,
    /// An orthogonal state with these known values. Always optional: absent
    /// reads as `Unknown`, whatever `required` says.
    State(&'static [&'static str]),
    /// Any profile value, carried as-is.
    Opaque,
}

/// How a state field reads. Only `Known` can match a specific value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateReading<'a> {
    Known(&'a str),
    /// Absent, or explicitly `"unknown"`.
    Unknown,
    /// A value this reader's schema does not list: written by a newer client.
    Unrecognized(&'a str),
}

/// The digest identity of a record: `sha256:<64 lowercase hex>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RecordId(String);

/// A decoded record: validated against one schema, in canonical form.
#[derive(Debug, Clone)]
pub struct Record {
    schema: &'static RecordSchema,
    object: Object,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    #[error(transparent)]
    Json(#[from] CanonicalJsonError),
    #[error("a record must be a JSON object")]
    NotAnObject,
    #[error("unsupported record schema {schema:?}")]
    UnsupportedSchema { schema: String },
    #[error("record requires capability {capability:?}, which this reader does not support")]
    UnsupportedCapability { capability: String },
    #[error("missing required field {field:?}")]
    MissingField { field: String },
    #[error("field {field:?} has the wrong type")]
    WrongType { field: String },
    #[error(
        "field {field:?} needs capability {capability:?}, but the record's `requires` does not list it; add it, ideally from RecordSchema::required_capabilities, so that older readers refuse the record instead of misreading it"
    )]
    UndeclaredCapability { field: String, capability: String },
    #[error("field {field:?} must be a decimal string without leading zeros")]
    InvalidDecimal { field: String },
    #[error("set field {field:?} repeats {member:?}")]
    DuplicateSetMember { field: String, member: String },
    #[error("malformed record id {encoded:?}: expected sha256:<64 lowercase hex>")]
    MalformedId { encoded: String },
}

impl RecordError {
    /// The stable refusal code shared with the golden vectors. Profile
    /// violations keep their [`CanonicalJsonError::code`].
    pub fn code(&self) -> &'static str {
        match self {
            Self::Json(error) => error.code(),
            Self::NotAnObject => "not_an_object",
            Self::UnsupportedSchema { .. } => "unsupported_schema",
            Self::UnsupportedCapability { .. } => "unsupported_capability",
            Self::MissingField { .. } => "missing_field",
            Self::WrongType { .. } => "wrong_type",
            Self::UndeclaredCapability { .. } => "undeclared_capability",
            Self::InvalidDecimal { .. } => "invalid_decimal",
            Self::DuplicateSetMember { .. } => "duplicate_set_member",
            Self::MalformedId { .. } => "malformed_id",
        }
    }
}

#[cfg(test)]
mod tests;
