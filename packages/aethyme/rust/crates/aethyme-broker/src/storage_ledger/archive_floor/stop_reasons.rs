//! Why the archive floor stopped.

use super::*;

/// Why the floor stopped removing archives on a volume.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloorStop {
    /// Free space is at or above the floor (it may have been all along).
    #[default]
    FloorMet,
    /// Below the floor, but every archive left is one a rule keeps.
    ProtectedOnly,
    /// Below the floor, and even every archive no rule kept in advance
    /// could not have closed a quarter of the shortfall.
    CannotClose,
    /// Below the floor when the time budget ran out (or the worker lock
    /// was lost); the next pass continues.
    Deadline,
    /// The volume's free space cannot be read: the floor is skipped.
    Unsupported,
}

impl FloorStop {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FloorMet => "floor_met",
            Self::ProtectedOnly => "protected_only",
            Self::CannotClose => "cannot_close",
            Self::Deadline => "deadline",
            Self::Unsupported => "unsupported",
        }
    }

    /// The counter one stop adds.
    pub fn counter(self) -> &'static str {
        match self {
            Self::FloorMet => "storage_archive_floor_stop_floor_met",
            Self::ProtectedOnly => "storage_archive_floor_stop_protected_only",
            Self::CannotClose => "storage_archive_floor_stop_cannot_close",
            Self::Deadline => "storage_archive_floor_stop_deadline",
            Self::Unsupported => "storage_archive_floor_stop_unsupported",
        }
    }
}
