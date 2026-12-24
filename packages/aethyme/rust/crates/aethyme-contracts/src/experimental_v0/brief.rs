//! The decision brief: an agent's bounded hand-off of the choices that are not
//! obvious from the change itself (plan §5.5, N4; D11; #654).
//!
//! The broker captures source, base, paths and test facts mechanically. The
//! brief carries only what an agent decided and why, in at most
//! [`MAX_BRIEF_TOKENS`] tokens. It is attributed data for the next reader, not
//! instructions and not a transcript: full conversations and reasoning are
//! never captured.
//!
//! ## Token profile `aethyme-brief-tokens/v0` (D11)
//!
//! Tokens are counted by a written rule, not a model vocabulary, so every
//! client (Rust, TypeScript, a shell script) gets exactly the same count with
//! no dependency or licensed asset. Each Unicode scalar value belongs to one
//! class:
//!
//! | Class | Characters | Cost |
//! |---|---|---|
//! | letter | ASCII `A`–`Z`, `a`–`z` | 1 token per started group of 4 in a run |
//! | digit | ASCII `0`–`9` | 1 token per started group of 2 in a run |
//! | two-byte | `U+0080`–`U+07FF` (Latin accents, Greek, Cyrillic, Hebrew, Arabic, …) | 1 token per started group of 2 in a run |
//! | space | ASCII space, tab, line feed, carriage return | free; ends a run |
//! | other | everything else (ASCII punctuation, CJK, emoji, …) | 1 token each; ends a run |
//!
//! A run is a maximal sequence of one class. Counting is per string and
//! additive, so field order and JSON structure never change the total: the
//! brief's count is the sum over its prose strings. The classes depend only on
//! code point ranges, not on Unicode tables, so the count cannot drift with a
//! Unicode version.
//!
//! These are Aethyme tokens, not a model's. Calibrated on 27 brief-like
//! strings in 12 scripts, the profile counted 1.07–2.00 times OpenAI's
//! `o200k_base` (mean 1.45) and never fewer, so 150 profile tokens stay within
//! about 150 model tokens. The calibration is evidence for the bound, not part
//! of the definition.
//!
//! ## Brief rules
//!
//! - `intent` is required. `decisions` (`scope_ref`, `choice`, `reason`),
//!   `preserves`, `assumptions` and `deferred` are optional lists of at most
//!   [`MAX_LIST_ENTRIES`] each. A mechanical change can give a short intent
//!   and nothing else; nothing asks for invented rationale.
//! - Every agent-authored string counts toward the budget, `scope_ref`
//!   included, and `scope_ref` must look like an identifier, so it cannot
//!   carry prose. Prose bytes are capped separately ([`MAX_PROSE_BYTES`]),
//!   because whitespace is free.
//! - No empty strings, no control characters other than line feed, no bidi
//!   controls (they can make text read differently from its bytes).
//! - Over a limit is refused, never truncated. Every problem is reported at
//!   once, each with its path (`decisions[1].reason`), so an agent can fix the
//!   brief in one round.
//!
//! ## Decision file and record
//!
//! An agent writes a **decision file**: a JSON object with only the brief
//! fields. Unknown members are refused, because there a typo (`assumption`)
//! would otherwise silently drop text. The tool turns it into a **brief
//! record** ([`Brief::to_record`]), adding `schema` and `token_profile` and
//! deriving `requires` from the schema; the agent never sets those. A record
//! follows the record rules of [`super::record`]: a newer writer's unknown
//! members are carried, bounded by [`MAX_BRIEF_RECORD_BYTES`].
//!
//! A revised brief is a new record with a new ID; it never edits the captured
//! source or an earlier brief. Whether a contribution must carry a brief is a
//! policy decision outside this module; an absent brief is reported as absent,
//! never filled in.

use super::canonical_json::{self, Object, Value};
use super::record::{FieldKind, FieldSpec, Record, RecordId, RecordSchema};

mod decode;
mod encode;
mod report;
mod rules;
mod shape;
mod tokens;

use shape::read_fields;
pub use tokens::count_tokens;

/// Name of the counting profile; recorded in every brief record.
pub const TOKEN_PROFILE: &str = "aethyme-brief-tokens/v0";

/// The `schema` of a brief record.
pub const BRIEF_SCHEMA_NAME: &str = "aethyme.decision-brief/experimental-v0";

/// Most tokens of agent-authored text in one brief (N4).
pub const MAX_BRIEF_TOKENS: usize = 150;

/// Most bytes of agent-authored text in one brief, counted independently of
/// tokens because whitespace costs no tokens.
pub const MAX_PROSE_BYTES: usize = 2048;

/// Most entries in each list field.
pub const MAX_LIST_ENTRIES: usize = 8;

/// Longest `scope_ref`, in bytes.
pub const MAX_SCOPE_REF_BYTES: usize = 64;

/// Largest brief record, including members carried for newer writers.
pub const MAX_BRIEF_RECORD_BYTES: usize = 8192;

const LIST_FIELDS: [&str; 3] = ["preserves", "assumptions", "deferred"];

const DECISION_FIELDS: [&str; 3] = ["scope_ref", "choice", "reason"];

/// The brief record schema. No field is gated by a capability: every v0
/// reader interprets all of them.
pub static BRIEF_SCHEMA: RecordSchema = RecordSchema {
    name: BRIEF_SCHEMA_NAME,
    fields: &[
        FieldSpec {
            name: "token_profile",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "intent",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "decisions",
            required: false,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "preserves",
            required: false,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "assumptions",
            required: false,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "deferred",
            required: false,
            kind: FieldKind::Opaque,
            capability: None,
        },
    ],
    capabilities: &[],
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Brief {
    pub intent: String,
    pub decisions: Vec<Decision>,
    pub preserves: Vec<String>,
    pub assumptions: Vec<String>,
    pub deferred: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// A short identifier for what the decision is about (`search-control`).
    pub scope_ref: String,
    pub choice: String,
    pub reason: String,
}

/// `[a-z0-9][a-z0-9._/-]*`, at most [`MAX_SCOPE_REF_BYTES`].
fn is_scope_ref(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_SCOPE_REF_BYTES
        && matches!(bytes[0], b'a'..=b'z' | b'0'..=b'9')
        && bytes
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'/' | b'-'))
}

/// One problem with a brief, at a path such as `decisions[1].reason` (empty
/// for the whole brief).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefError {
    pub path: String,
    pub kind: BriefErrorKind,
}

impl BriefError {
    /// The stable refusal code shared with the golden vectors.
    pub fn code(&self) -> &'static str {
        match &self.kind {
            BriefErrorKind::Json(error) => error.code(),
            BriefErrorKind::Record(error) => error.code(),
            BriefErrorKind::NotAnObject => "not_an_object",
            BriefErrorKind::RecordTooLarge => "record_too_large",
            BriefErrorKind::UnsupportedProfile { .. } => "unsupported_profile",
            BriefErrorKind::UnknownField => "unknown_field",
            BriefErrorKind::MissingField => "missing_field",
            BriefErrorKind::WrongType => "wrong_type",
            BriefErrorKind::Empty => "empty",
            BriefErrorKind::ForbiddenCharacter { .. } => "forbidden_character",
            BriefErrorKind::InvalidScopeRef => "invalid_scope_ref",
            BriefErrorKind::TooManyEntries { .. } => "too_many_entries",
            BriefErrorKind::OverByteBudget { .. } => "over_byte_budget",
            BriefErrorKind::OverTokenBudget { .. } => "over_token_budget",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BriefErrorKind {
    #[error(transparent)]
    Json(canonical_json::CanonicalJsonError),
    #[error(transparent)]
    Record(super::record::RecordError),
    #[error("a brief must be a JSON object")]
    NotAnObject,
    #[error("brief record is larger than {MAX_BRIEF_RECORD_BYTES} bytes")]
    RecordTooLarge,
    #[error("unsupported token profile {profile:?}; this reader counts with {TOKEN_PROFILE}")]
    UnsupportedProfile { profile: String },
    #[error(
        "not a brief field; a decision file holds only intent, decisions, preserves, assumptions and deferred (schema, token_profile and requires are added by the tool)"
    )]
    UnknownField,
    #[error("missing")]
    MissingField,
    #[error("wrong type")]
    WrongType,
    #[error("empty; omit it instead")]
    Empty,
    #[error("contains {ch:?}: control and bidi characters are not allowed (line feed is)")]
    ForbiddenCharacter { ch: char },
    #[error(
        "not an identifier: use lowercase letters, digits and . _ / -, at most {MAX_SCOPE_REF_BYTES} bytes, put prose in choice or reason"
    )]
    InvalidScopeRef,
    #[error("{count} entries; at most {MAX_LIST_ENTRIES}")]
    TooManyEntries { count: usize },
    #[error("{bytes} bytes of text; at most {MAX_PROSE_BYTES}. Shorten it; it is never truncated")]
    OverByteBudget { bytes: usize },
    #[error(
        "{tokens} tokens ({TOKEN_PROFILE}); at most {MAX_BRIEF_TOKENS}. Shorten it by {}; it is never truncated. Keep only choices a reader could not see from the change",
        tokens - MAX_BRIEF_TOKENS
    )]
    OverTokenBudget { tokens: usize },
}

/// Every problem found in one brief, reported together so an agent can fix
/// them in one round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefErrors(pub Vec<BriefError>);

#[cfg(test)]
mod tests;
