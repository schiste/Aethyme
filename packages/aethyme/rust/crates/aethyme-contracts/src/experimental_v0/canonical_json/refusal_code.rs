//! The stable refusal code of each profile violation.

use super::*;

impl CanonicalJsonError {
    /// The stable refusal code shared with other implementations and the
    /// golden vectors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::ByteOrderMark => "byte_order_mark",
            Self::InvalidUtf8 => "invalid_utf8",
            Self::Syntax { .. } => "syntax",
            Self::TrailingData { .. } => "trailing_data",
            Self::TooDeep { .. } => "too_deep",
            Self::TooManyEntries { .. } => "too_many_entries",
            Self::DuplicateKey { .. } => "duplicate_key",
            Self::NullValue { .. } => "null_value",
            Self::NonIntegerNumber { .. } => "non_integer_number",
            Self::IntegerOutOfRange { .. } => "integer_out_of_range",
            Self::NegativeZero { .. } => "negative_zero",
            Self::LoneSurrogate { .. } => "lone_surrogate",
            Self::Noncharacter { .. } => "noncharacter",
            Self::StringTooLong { .. } => "string_too_long",
        }
    }
}
