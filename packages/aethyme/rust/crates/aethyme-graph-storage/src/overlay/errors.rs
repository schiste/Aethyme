//! Why an overlay cannot be built, encoded or decoded.

use crate::layout::InvalidPath;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayBuildError {
    /// `kind` failed [`validate_module_name`](crate::layout::validate_module_name).
    Kind(InvalidPath),
    /// `producer_version` was empty. Producers must always stamp
    /// a non-empty logic-version identifier.
    EmptyProducerVersion,
}

impl std::fmt::Display for OverlayBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Kind(e) => write!(f, "OverlayFragment: invalid kind: {e}"),
            Self::EmptyProducerVersion => {
                f.write_str("OverlayFragment: producer_version must not be empty")
            }
        }
    }
}

impl std::error::Error for OverlayBuildError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayEncodeError {
    Bincode { message: String },
}

impl std::fmt::Display for OverlayEncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bincode { message } => {
                write!(f, "OverlayFragment encode failed: {message}")
            }
        }
    }
}

impl std::error::Error for OverlayEncodeError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayDecodeError {
    /// No producer expectation was supplied. An unchecked read is not allowed.
    EmptyExpectedProducerVersion,
    /// The bytes parse, but were produced by different logic. Re-run the producer.
    ProducerVersionMismatch {
        expected: Box<str>,
        found: Box<str>,
    },
    Bincode {
        message: String,
    },
    /// Wire-format version on disk differs from the reader's.
    /// Re-run the producer to get a current overlay.
    SchemaVersionMismatch {
        expected: u32,
        found: u32,
    },
    /// The `kind` field on disk doesn't match what the caller
    /// asked for. Usually means the wrong `P` was supplied or the
    /// filename was tampered with.
    KindMismatch {
        expected: Box<str>,
        found: Box<str>,
    },
}

impl std::fmt::Display for OverlayDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyExpectedProducerVersion => {
                f.write_str("OverlayFragment reader requires a nonempty expected producer_version")
            }
            Self::ProducerVersionMismatch { expected, found } => write!(
                f,
                "OverlayFragment producer_version mismatch: expected {expected:?}, found {found:?}. Re-run the producer.",
            ),
            Self::Bincode { message } => {
                write!(f, "OverlayFragment decode failed: {message}")
            }
            Self::SchemaVersionMismatch { expected, found } => write!(
                f,
                "OverlayFragment schema_version mismatch: reader \
                 expects {expected}, overlay was written with {found}. \
                 Re-run the producer.",
            ),
            Self::KindMismatch { expected, found } => write!(
                f,
                "OverlayFragment kind mismatch: expected {expected:?}, \
                 file contains {found:?}",
            ),
        }
    }
}

impl std::error::Error for OverlayDecodeError {}
