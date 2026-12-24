//! The analysis result envelope: what an analysis answer is about, and how far
//! it can be trusted (plan §5.7, §6.11; D38, D44, D47; AQ0; #655).
//!
//! Analysis is advisory. It never changes gate, lease or acceptance
//! authority, and every envelope says so (`authority: advisory_analysis`).
//! What the envelope adds is honesty about scope: an answer names its exact
//! subject and analysis profile, and four independent dimensions say how much
//! of it is known.
//!
//! | Dimension | Values | Meaning |
//! |---|---|---|
//! | `outcome` | available, unavailable, incompatible | Did the query produce a result at all? |
//! | `freshness` | exact, stale | Is the analysis bound to the stated subject? |
//! | `coverage` | complete_within_profile, partial | Did the declared model and query run to completion? |
//! | `limits` | within_limits, truncated | Did a budget cut the result short? |
//!
//! They are separate because they fail separately: a result can be exact for
//! its source and partial in coverage at once, and no scalar confidence can
//! express that (§5.7). Each is a state field of the [record](super::record)
//! layer, so a missing or unrecognized value reads as unknown, never as the
//! good value. `complete_within_profile` means the declared model ran to
//! completion, not that every runtime effect was found.
//!
//! **Empty is not absence.** [`AnalysisEnvelope::absence_is_evidence`] is true
//! only when all four dimensions are at their best known value. In every other
//! case an empty result says nothing about whether impact, references or
//! callers exist.
//!
//! ## Subjects and profiles
//!
//! A subject is an exact [`SourceSnapshotId`](super::SourceSnapshotId), a
//! **legacy Git revision**, or a **changed-path set**. Today's engine binds analysis to a committed
//! revision and a digest over Git object ids (L0 slice D), not to raw bytes, so
//! the baseline adapter must use the legacy form and cannot claim a
//! `SourceSnapshotId` it never computed. Likewise today's impact query takes a
//! list of changed paths, not a candidate tree, so its candidate subject is a
//! changed-path set.
//!
//! A profile is either **pinned** (the [`RecordId`] of an
//! `aethyme.analysis-profile` record naming producer, versions, languages,
//! edge kinds and configuration) or **legacy** (a name such as
//! `aethyme-engine/0.8.26/graph-impact-calls`, standing for whatever that
//! engine version did). Two results are comparable only under the same
//! profile ([`compare_profiles`]); otherwise the answer is
//! `incompatible_analysis_profile`, never a comparison of unrelated meanings.

use super::SourceSnapshotId;
use super::canonical_json::{Object, Value};
use super::record::{
    FieldKind, FieldSpec, Record, RecordError, RecordId, RecordSchema, StateReading,
};

mod cursor;
mod decode;
mod encode;
mod judgement;
mod reading;
mod vocabulary;

pub use judgement::compare_profiles;
use reading::{read_profile, read_subject};

/// The `schema` of an analysis result record.
pub const ANALYSIS_RESULT_SCHEMA_NAME: &str = "aethyme.analysis-result/experimental-v0";

/// The `schema` of an analysis profile record; its ID pins a profile.
pub const ANALYSIS_PROFILE_SCHEMA_NAME: &str = "aethyme.analysis-profile/experimental-v0";

/// The only authority an analysis result can carry.
pub const ADVISORY_AUTHORITY: &str = "advisory_analysis";

const OUTCOMES: &[&str] = &["available", "unavailable", "incompatible"];

const FRESHNESS: &[&str] = &["exact", "stale"];

const COVERAGE: &[&str] = &["complete_within_profile", "partial"];

const LIMITS: &[&str] = &["within_limits", "truncated"];

const OPERATIONS: [&str; 4] = [
    "resolve_symbol",
    "find_references",
    "describe_change",
    "explain_impact",
];

const fn field(name: &'static str, required: bool, kind: FieldKind) -> FieldSpec {
    FieldSpec {
        name,
        required,
        kind,
        capability: None,
    }
}

/// The analysis result record schema.
pub static ANALYSIS_RESULT_SCHEMA: RecordSchema = RecordSchema {
    name: ANALYSIS_RESULT_SCHEMA_NAME,
    fields: &[
        field("operation", true, FieldKind::String),
        field("subject", true, FieldKind::Opaque),
        field("base_subject", false, FieldKind::Opaque),
        field("profile", true, FieldKind::Opaque),
        field("authority", true, FieldKind::String),
        field("outcome", false, FieldKind::State(OUTCOMES)),
        field("freshness", false, FieldKind::State(FRESHNESS)),
        field("coverage", false, FieldKind::State(COVERAGE)),
        field("limits", false, FieldKind::State(LIMITS)),
        field("reason", false, FieldKind::String),
        field("gaps", false, FieldKind::StringSet),
        field("heuristic_confidence", false, FieldKind::String),
        field("provenance", false, FieldKind::Opaque),
        field("limit_detail", false, FieldKind::Opaque),
        field("result", false, FieldKind::Opaque),
    ],
    capabilities: &[],
};

/// The analysis profile record schema. Its record ID is the pinned profile
/// identity, so any change to what it lists is a new profile.
pub static ANALYSIS_PROFILE_SCHEMA: RecordSchema = RecordSchema {
    name: ANALYSIS_PROFILE_SCHEMA_NAME,
    fields: &[
        field("producer", true, FieldKind::String),
        field("producer_version", true, FieldKind::String),
        field("schema_version", true, FieldKind::String),
        field("languages", true, FieldKind::StringSet),
        field("edge_kinds", true, FieldKind::StringSet),
        field("configuration_digest", false, FieldKind::String),
        field("limits", false, FieldKind::Opaque),
    ],
    capabilities: &[],
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    ResolveSymbol,
    FindReferences,
    DescribeChange,
    ExplainImpact,
}

/// What an analysis is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// Exact source bytes (#652).
    Snapshot(SourceSnapshotId),
    /// A committed Git revision, as the current engine binds analysis. Raw
    /// byte identity is not established.
    LegacyGitRevision(String),
    /// A set of changed paths, identified by the legacy graph-impact digest
    /// (lowercase hex SHA-256 of the JSON array of sorted, unique paths). It
    /// names which paths changed, not their content: it is not a candidate
    /// snapshot.
    ChangedPaths(String),
}

/// Which observation method produced the analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileRef {
    /// The ID of an `aethyme.analysis-profile` record.
    Pinned(RecordId),
    /// A named legacy behaviour, e.g. `aethyme-engine/0.8.26/graph-impact-calls`.
    Legacy(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Available,
    Unavailable,
    Incompatible,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Exact,
    Stale,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    CompleteWithinProfile,
    Partial,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limits {
    WithinLimits,
    Truncated,
    Unknown,
}

/// The single most severe reading of an envelope, for consumers that need
/// one word. The dimensions remain the source of truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// Every dimension at its best known value.
    Complete,
    /// Coverage partial, or a dimension unknown.
    Partial,
    Truncated,
    Stale,
    Unavailable,
    Incompatible,
}

/// A decoded analysis result envelope.
#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisEnvelope {
    pub operation: Operation,
    pub subject: Subject,
    pub base_subject: Option<Subject>,
    pub profile: ProfileRef,
    pub outcome: Outcome,
    pub freshness: Freshness,
    pub coverage: Coverage,
    pub limits: Limits,
    /// Why the outcome is not `available`, or what a gap means.
    pub reason: Option<String>,
    /// Named coverage gaps (`missing_edge_kind:calls`, `truncated`, …).
    pub gaps: Vec<String>,
    /// A producer's own confidence label. Kept for display only: it never
    /// implies coverage or freshness.
    pub heuristic_confidence: Option<String>,
    /// Producer, engine and digest provenance, carried as-is.
    pub provenance: Option<Value>,
    /// Budget details, carried as-is.
    pub limit_detail: Option<Value>,
    /// The operation's result. Present only when the outcome is available.
    pub result: Option<Value>,
}

/// A continuation token for a paged query. It pins one analysis view and one
/// query, so pages from different generations can never be mixed (§6.11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub view: String,
    pub query_digest: String,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnalysisError {
    #[error(transparent)]
    Record(#[from] RecordError),
    #[error("unsupported analysis operation {operation:?}")]
    UnsupportedOperation { operation: String },
    #[error(
        "an analysis result must carry authority {ADVISORY_AUTHORITY:?}; analysis never grants gate, lease or acceptance authority"
    )]
    NotAdvisory,
    #[error("{field} is malformed")]
    Malformed { field: String },
    #[error(
        "describe_change and explain_impact need a base_subject; other operations must not have one"
    )]
    BaseSubjectMismatch,
    #[error("a result is present but the outcome is not available")]
    ResultWithoutOutcome,
    #[error("incompatible_analysis_profile: {base} vs {candidate}")]
    IncompatibleProfile { base: String, candidate: String },
    #[error("the cursor belongs to another analysis view or query; restart the query")]
    StaleCursor,
}

impl AnalysisError {
    /// The stable refusal code shared with the golden vectors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Record(error) => error.code(),
            Self::UnsupportedOperation { .. } => "unsupported_operation",
            Self::NotAdvisory => "not_advisory",
            Self::Malformed { .. } => "malformed",
            Self::BaseSubjectMismatch => "base_subject_mismatch",
            Self::ResultWithoutOutcome => "result_without_outcome",
            Self::IncompatibleProfile { .. } => "incompatible_analysis_profile",
            Self::StaleCursor => "stale_cursor",
        }
    }
}

/// The digest a pinned profile is known by, for callers building one from a
/// profile record they already decoded.
pub fn profile_id(profile_record: &Record) -> Option<RecordId> {
    (profile_record.schema() == ANALYSIS_PROFILE_SCHEMA_NAME).then(|| profile_record.id())
}

#[cfg(test)]
mod tests;
