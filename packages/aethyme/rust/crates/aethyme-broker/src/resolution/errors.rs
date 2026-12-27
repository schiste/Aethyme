//! Errors and their stable codes.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum ResolutionError {
    #[error(transparent)]
    Compose(#[from] ComposeError),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error("collaboration state: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    InvalidRequest(String),
    #[error("resolution request {record}: {detail}")]
    RecordMismatch { record: String, detail: String },
    #[error(
        "asynchronous resolution attempts require schema {required} or newer (store schema {actual})"
    )]
    UnsupportedSchema { required: i64, actual: i64 },
    #[error("{path} in {snapshot} is not an input of this resolution request")]
    OutOfScopeRead { snapshot: String, path: String },
}

impl ResolutionError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Compose(error) => error.code(),
            Self::Archive(error) => error.code(),
            Self::Sqlite(_) => "sqlite",
            Self::InvalidRequest(_) => "invalid_request",
            Self::RecordMismatch { .. } => "record_mismatch",
            Self::UnsupportedSchema { .. } => "unsupported_schema",
            Self::OutOfScopeRead { .. } => "out_of_scope_read",
        }
    }
}

pub(super) fn invalid(detail: impl Into<String>) -> ResolutionError {
    ResolutionError::InvalidRequest(detail.into())
}
