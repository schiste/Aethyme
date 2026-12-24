//! Why a wave operation was refused.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum WaveError {
    #[error("invalid wave: {0}")]
    Invalid(String),
    #[error("wave or target is no longer current")]
    Stale,
    #[error("an earlier dispatch has an unknown outcome; reconcile it before retrying")]
    OutcomeUnknown,
    #[error("resolution requests for accepted-baseline incremental compositions are unsupported")]
    ResolutionUnsupported,
    #[error("capture notice admission failed: {0}")]
    CaptureNotice(String),
    #[error(transparent)]
    Target(#[from] TargetError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Compose(#[from] composer::ComposeError),
    #[error(transparent)]
    Resolution(Box<resolution::ResolutionError>),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl From<resolution::ResolutionError> for WaveError {
    fn from(error: resolution::ResolutionError) -> Self {
        Self::Resolution(Box::new(error))
    }
}
