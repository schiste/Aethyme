//! The errors of storage planning and apply.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error(transparent)]
    Git(#[from] crate::GitError),
    #[error("cannot inspect host worktree storage at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot inspect the broker ledger for {repository_root}: {source}")]
    Store {
        repository_root: PathBuf,
        #[source]
        source: crate::BrokerError,
    },
    #[error("host worktree storage is unavailable: {reason}")]
    Unavailable { reason: String },
    #[error("storage confirmation must be a full SHA-256 digest")]
    ConfirmationNotSha256,
    #[error(
        "the reviewed host storage plan no longer matches current state; nothing was removed; review a new plan with `aethyme broker gc storage plan` and confirm its digest"
    )]
    ConfirmationMismatch,
}
