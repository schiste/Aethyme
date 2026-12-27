//! Capture errors and their stable codes.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error(
        "{text:?} is not a valid operation ID: use 1-128 ASCII letters, digits, '.', '_', ':' or '-'"
    )]
    InvalidOperationId { text: String },
    #[error(
        "operation {operation_id} was already used for a different request; use a new \
         operation ID for new inputs"
    )]
    ConflictingOperation { operation_id: String },
    #[error(
        "capture needs about {needed} bytes but only {available} are free and {reserved} are \
         reserved by other captures, which would leave less than the {floor}-byte floor; free \
         space or wait for active captures to finish"
    )]
    InsufficientSpace {
        needed: u64,
        available: u64,
        reserved: u64,
        floor: u64,
    },
    #[error("capture {operation_id} was refused ({code}): {detail}")]
    Refused {
        operation_id: String,
        code: String,
        detail: String,
    },
    #[error("capture {operation_id} failed ({code}): {detail}; retry the same operation")]
    Failed {
        operation_id: String,
        code: String,
        detail: String,
    },
    #[error("capture {operation_id} was aborted")]
    Aborted { operation_id: String },
    #[error(
        "capture {operation_id} is committed; releasing its source is reclamation's job (#659)"
    )]
    AlreadyCommitted { operation_id: String },
    #[error("no capture operation {operation_id}")]
    UnknownOperation { operation_id: String },
    #[error("capture {operation_id} has a receipt that is inconsistent with the store: {detail}")]
    CorruptReceipt {
        operation_id: String,
        detail: String,
    },
    #[error("capture {operation_id} has no committed receipt")]
    NoCommittedReceipt { operation_id: String },
    #[error("confirmation does not match the committed receipt for capture {operation_id}")]
    ConfirmationMismatch { operation_id: String },
    #[cfg(test)]
    #[error("injected fault at {0:?}")]
    Injected(FaultPoint),
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("collaboration state: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    State(#[from] CollaborationStateError),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    Authority(#[from] crate::local_authority::AuthorityError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Gc(#[from] crate::collaboration_gc::GcError),
}

impl CaptureError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidOperationId { .. } => "invalid_operation_id",
            Self::ConflictingOperation { .. } => "conflicting_operation",
            Self::InsufficientSpace { .. } => "insufficient_space",
            Self::Refused { .. } => "refused",
            Self::Failed { .. } => "failed",
            Self::Aborted { .. } => "aborted",
            Self::AlreadyCommitted { .. } => "already_committed",
            Self::UnknownOperation { .. } => "unknown_operation",
            Self::CorruptReceipt { .. } => "corrupt_receipt",
            Self::NoCommittedReceipt { .. } => "no_receipt",
            Self::ConfirmationMismatch { .. } => "confirmation_mismatch",
            Self::Authority(crate::local_authority::AuthorityError::Frozen) => "authority_frozen",
            Self::Authority(crate::local_authority::AuthorityError::Stale) => "authority_stale",
            Self::Authority(_) => "authority_unavailable",
            Self::Sensitive(crate::collaboration_sensitive::SensitiveError::Quarantined) => {
                "quarantined"
            }
            Self::Sensitive(_) => "sensitive_response",
            Self::Gc(error) => error.code(),
            Self::Archive(error) => error.code(),
            #[cfg(test)]
            Self::Injected(_) => "injected",
            Self::Io { .. } => "io",
            Self::Sqlite(_) => "sqlite",
            Self::State(_) => "state",
        }
    }
}
