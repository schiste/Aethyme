//! How a failed restore is shown and converted.

use super::*;

impl std::fmt::Display for RestoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSnapshot => write!(formatter, "no snapshot to restore"),
            Self::Conflicted { paths } => write!(
                formatter,
                "snapshot_restore_conflicted: {}",
                paths.join(", ")
            ),
            Self::VerifyFailed { expected, actual } => write!(
                formatter,
                "snapshot_restore_verify_failed: expected {expected}, found {actual}"
            ),
            Self::Snapshot(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for RestoreError {}

impl From<SnapshotError> for RestoreError {
    fn from(error: SnapshotError) -> Self {
        Self::Snapshot(error)
    }
}

impl From<GitError> for RestoreError {
    fn from(error: GitError) -> Self {
        Self::Snapshot(error.into())
    }
}
