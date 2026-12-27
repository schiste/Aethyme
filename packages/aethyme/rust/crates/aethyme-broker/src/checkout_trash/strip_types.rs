//! A stripped directory and why one is not moved.

use super::*;

/// A regenerable directory renamed out of a checkout into the pool's trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StrippedDirectory {
    pub(crate) trash_dir: PathBuf,
    pub(crate) entry: String,
    pub(crate) row: TrashRow,
}

/// Why a directory was not moved out of its checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StripMoveRefusal {
    /// A component of the path is a symbolic link, not a directory, or the
    /// path is malformed.
    NotARealDirectory(String),
    /// The directory, or a component above it, is on another device than
    /// the checkout (a mount point), or the trash is.
    CrossesDevice,
    /// Anything else (the trash, the rename, the record): the directory
    /// stays where it is. Which step failed and why is kept
    /// ([`StripMoveFailure`]) and counted.
    Failed(StripMoveFailure),
}

/// The step of [`move_directory_to_trash`] that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StripMoveStep {
    /// The checkout is not directly inside the pool, or has no usable name.
    Pool,
    /// Opening (or creating) the pool's checkout trash.
    TrashOpen,
    /// Inspecting the checkout, a parent or the trash (`fstat`).
    Stat,
    /// Recording the pending trash row in the broker's store.
    RecordPending,
    /// The exclusive rename into the trash.
    Rename,
}

impl StripMoveStep {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Pool => "pool",
            Self::TrashOpen => "trash_open",
            Self::Stat => "stat",
            Self::RecordPending => "record_pending",
            Self::Rename => "rename",
        }
    }
}

impl std::fmt::Display for StripMoveRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotARealDirectory(reason) => formatter.write_str(reason),
            Self::Failed(failure) => formatter.write_str(&failure.message),
            Self::CrossesDevice => formatter.write_str("the directory is on another device"),
        }
    }
}
