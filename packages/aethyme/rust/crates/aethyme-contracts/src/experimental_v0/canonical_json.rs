//! The canonical JSON profile every v0 record is encoded in (plan §5.3).
//!
//! Records are exchanged as JSON and identified by a digest of one canonical
//! byte form, so two implementations must agree on which inputs are valid and
//! on the exact bytes each valid input canonicalizes to. Any JSON parser
//! accepts more than that: duplicate keys (most keep the last), `1.0` vs `1`,
//! integers beyond what JavaScript can represent, lone UTF-16 surrogates. This
//! module is a strict parser for a small profile instead.
//!
//! ## Profile (v0)
//!
//! Input is JSON (RFC 8259) restricted as follows. Each refusal has a stable
//! code ([`CanonicalJsonError::code`]) shared with the golden vectors.
//!
//! - UTF-8 without a byte order mark; at most [`MAX_DOCUMENT_BYTES`].
//! - Containers nest at most [`MAX_DEPTH`] deep and hold at most
//!   [`MAX_CONTAINER_ENTRIES`] entries. Strings, keys included, decode to at
//!   most [`MAX_STRING_BYTES`].
//! - **No `null`.** An optional value is absent; one meaning has one encoding.
//! - **Integers only**, in `±(2^53 − 1)`, so that a JavaScript consumer reads
//!   them without precision loss. No fraction, exponent or `-0`. A larger
//!   quantity or a counter is a decimal string, chosen by the record schema.
//! - Strings are Unicode scalar values: lone surrogate escapes and Unicode
//!   noncharacters are refused (I-JSON, RFC 7493).
//! - **Duplicate keys are refused**, compared after unescaping (`"a"` and
//!   `"a"` are the same key).
//!
//! ## Canonical form
//!
//! The JSON Canonicalization Scheme (RFC 8785) restricted to this profile: no
//! insignificant whitespace; object members sorted by the UTF-16 code units of
//! their keys; strings escape only `"`, `\`, and control characters (`\b`,
//! `\f`, `\n`, `\r`, `\t`, otherwise `\u00xx` in lowercase hex), everything
//! else is literal UTF-8; integers in plain decimal. Because the profile has no
//! floating-point numbers, the hardest part of RFC 8785 (ECMAScript number
//! formatting) never arises.
//!
//! Canonicalization never alters content: no Unicode normalization, no
//! trimming, no case folding. Two inputs canonicalize to the same bytes if and
//! only if they are the same JSON value.

mod container;
mod cursor;
mod object;
mod refusal_code;
mod scalar;
mod size;
mod string;
mod write;

pub(crate) use size::{bounded_canonical_array_size, bounded_canonical_size};

/// Largest accepted document, in bytes.
pub const MAX_DOCUMENT_BYTES: usize = 1 << 20;

/// Deepest accepted container nesting; a top-level object is depth 1.
pub const MAX_DEPTH: usize = 32;

/// Largest accepted string or key, in decoded UTF-8 bytes.
pub const MAX_STRING_BYTES: usize = 64 * 1024;

/// Most members of one object or items of one array.
pub const MAX_CONTAINER_ENTRIES: usize = 4096;

/// Largest integer magnitude a JavaScript number holds exactly: `2^53 − 1`.
pub const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// A JSON value in the profile. There is no `Null` and no floating point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Integer(i64),
    String(String),
    Array(Vec<Value>),
    Object(Object),
}

/// Object members, unique and kept in canonical (UTF-16 key) order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Object {
    members: Vec<(String, Value)>,
}

impl Object {
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }
}

/// RFC 8785 member order: compare keys as sequences of UTF-16 code units. This
/// differs from code point order for characters outside the Basic
/// Multilingual Plane (`U+1F600` sorts before `U+FB01`).
pub fn utf16_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Why a document is outside the profile. `offset` is a byte offset into the
/// input, for diagnostics only; it is not part of the shared contract.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CanonicalJsonError {
    #[error("document is larger than {MAX_DOCUMENT_BYTES} bytes")]
    TooLarge,
    #[error("document starts with a UTF-8 byte order mark")]
    ByteOrderMark,
    #[error("document is not valid UTF-8")]
    InvalidUtf8,
    #[error("invalid JSON at byte {offset}: expected {expected}")]
    Syntax {
        offset: usize,
        expected: &'static str,
    },
    #[error("unexpected data after the JSON value at byte {offset}")]
    TrailingData { offset: usize },
    #[error("containers nest deeper than {MAX_DEPTH} at byte {offset}")]
    TooDeep { offset: usize },
    #[error("container holds more than {MAX_CONTAINER_ENTRIES} entries at byte {offset}")]
    TooManyEntries { offset: usize },
    #[error("duplicate object key {key:?}")]
    DuplicateKey { key: String },
    #[error("null at byte {offset}: omit an absent value instead")]
    NullValue { offset: usize },
    #[error(
        "non-integer number at byte {offset}: use an integer, or a decimal string for non-integer quantities"
    )]
    NonIntegerNumber { offset: usize },
    #[error("integer at byte {offset} is outside ±(2^53 − 1): use a decimal string")]
    IntegerOutOfRange { offset: usize },
    #[error("-0 at byte {offset}: write 0")]
    NegativeZero { offset: usize },
    #[error("lone UTF-16 surrogate escape at byte {offset}")]
    LoneSurrogate { offset: usize },
    #[error("Unicode noncharacter at byte {offset}")]
    Noncharacter { offset: usize },
    #[error("string at byte {offset} is longer than {MAX_STRING_BYTES} bytes")]
    StringTooLong { offset: usize },
}

/// Parse a document in the profile. The first violation found is reported.
pub fn parse(input: &[u8]) -> Result<Value, CanonicalJsonError> {
    if input.len() > MAX_DOCUMENT_BYTES {
        return Err(CanonicalJsonError::TooLarge);
    }
    if input.starts_with(b"\xEF\xBB\xBF") {
        return Err(CanonicalJsonError::ByteOrderMark);
    }
    let text = std::str::from_utf8(input).map_err(|_| CanonicalJsonError::InvalidUtf8)?;
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
    };
    parser.skip_whitespace();
    let value = parser.value(0)?;
    parser.skip_whitespace();
    if parser.pos != parser.bytes.len() {
        return Err(CanonicalJsonError::TrailingData { offset: parser.pos });
    }
    Ok(value)
}

/// Parse and return the canonical bytes in one step.
pub fn canonicalize(input: &[u8]) -> Result<Vec<u8>, CanonicalJsonError> {
    parse(input).map(|value| value.to_canonical_bytes())
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

#[cfg(test)]
mod tests;
