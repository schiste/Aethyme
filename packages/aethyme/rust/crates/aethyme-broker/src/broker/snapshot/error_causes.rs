//! What a snapshot error was, for messages and counters.

use super::*;

/// Whether the words of a failed Git child say the environment refused a
/// write.
pub(super) fn denied_by_environment(detail: &str) -> bool {
    detail.contains("Operation not permitted")
        || detail.contains("Permission denied")
        || detail.contains("insufficient permission")
}

impl SnapshotError {
    /// A failed Git child: an environment refusal when its words say so.
    pub(super) fn git_failure(detail: String) -> Self {
        if denied_by_environment(&detail) {
            Self::EnvironmentDenied(detail)
        } else {
            Self::Git(detail)
        }
    }

    /// The cause, for the counter and the record.
    pub(crate) fn cause(&self) -> &'static str {
        match self {
            Self::SubmoduleUnsaved { .. } => "submodule_unsaved",
            Self::TooLarge { .. } => "too_large",
            Self::NestedRepository { .. } => "nested_repository",
            Self::IndexFlags { .. } => "index_flags",
            Self::Deadline => "deadline",
            Self::Git(_) => "git",
            Self::Io(_) => "io",
            Self::EnvironmentDenied(_) => "environment_denied",
            Self::Sandboxed => "sandboxed",
        }
    }

    pub(super) fn counter(&self) -> &'static str {
        match self {
            Self::SubmoduleUnsaved { .. } => "checkout_snapshot_failed_submodule_unsaved",
            Self::TooLarge { .. } => "checkout_snapshot_failed_too_large",
            Self::NestedRepository { .. } => "checkout_snapshot_failed_nested_repository",
            Self::IndexFlags { .. } => "checkout_snapshot_failed_index_flags",
            Self::Deadline => "checkout_snapshot_failed_deadline",
            Self::Git(_) => "checkout_snapshot_failed_git",
            Self::Io(_) => "checkout_snapshot_failed_io",
            Self::EnvironmentDenied(_) => "checkout_snapshot_failed_environment_denied",
            // Not a failure: nothing was tried.
            Self::Sandboxed => "checkout_snapshot_skipped_sandboxed",
        }
    }
}
