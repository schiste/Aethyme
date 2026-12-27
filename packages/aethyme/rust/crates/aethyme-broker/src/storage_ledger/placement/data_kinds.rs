//! The kinds of data placed and why a placement fell back.

use super::*;

/// What is being placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Data {
    RecoveryArchives,
    GateCaches,
}

impl Data {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RecoveryArchives => "recovery_archives",
            Self::GateCaches => "gate_caches",
        }
    }
}

/// Why a storage placement fell back to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fallback {
    /// `[placement]` could not be read, or names a relative root.
    ConfigInvalid,
    /// No storage root was adopted.
    NoStorageRoot,
    /// Several were, and `storage_root` does not say which.
    AmbiguousStorageRoot,
    /// The root is missing, not a directory, or its volume is not mounted.
    Unavailable,
    /// The root is a symbolic link.
    Symlink,
    /// The root carries no adoption marker (or it is not a plain file).
    NotAdopted,
    /// The root or its marker belongs to another user.
    ForeignOwner,
    /// The root is on a network or unknown file system.
    NotLocal,
}

impl Fallback {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ConfigInvalid => "config_invalid",
            Self::NoStorageRoot => "no_storage_root",
            Self::AmbiguousStorageRoot => "ambiguous_storage_root",
            Self::Unavailable => "unavailable",
            Self::Symlink => "symlink",
            Self::NotAdopted => "not_adopted",
            Self::ForeignOwner => "foreign_owner",
            Self::NotLocal => "not_local",
        }
    }

    /// The counter one fallback adds.
    pub fn counter(self) -> &'static str {
        match self {
            Self::ConfigInvalid => "storage_placement_fallback_config_invalid",
            Self::NoStorageRoot => "storage_placement_fallback_no_storage_root",
            Self::AmbiguousStorageRoot => "storage_placement_fallback_ambiguous_storage_root",
            Self::Unavailable => "storage_placement_fallback_unavailable",
            Self::Symlink => "storage_placement_fallback_symlink",
            Self::NotAdopted => "storage_placement_fallback_not_adopted",
            Self::ForeignOwner => "storage_placement_fallback_foreign_owner",
            Self::NotLocal => "storage_placement_fallback_not_local",
        }
    }
}
