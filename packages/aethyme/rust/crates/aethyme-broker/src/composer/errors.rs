//! Composition errors and their stable codes.

use super::*;

pub(super) const fn field(name: &'static str, kind: FieldKind, required: bool) -> FieldSpec {
    FieldSpec {
        name,
        required,
        kind,
        capability: None,
    }
}

impl ComposeError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Archive(error) => error.code(),
            Self::InvalidRequest(_) => "invalid_request",
            Self::EngineBudget(_) => "budget_exhausted",
            Self::Git(_) => "git",
            Self::Io { .. } => "io",
            Self::SubjectMismatch { .. } => "subject_mismatch",
            Self::CandidateRetention(_) => "candidate_retention",
        }
    }
}

pub(super) fn io(path: &Path, source: std::io::Error) -> ComposeError {
    ComposeError::Io {
        path: path.to_path_buf(),
        source,
    }
}

pub(super) fn refused(reason: Refusal, detail: impl Into<String>) -> Refused {
    Refused(reason, detail.into())
}
