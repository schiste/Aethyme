//! The kinds named in a storage plan.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageFilesystemKind {
    Directory,
    Symlink,
    File,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageMarkerStatus {
    Valid,
    Missing,
    Invalid,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageDirectoryKind {
    Worktree,
    StrayDirectory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageSource {
    Disk,
    GitRegistration,
    SessionLedger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageCandidateKind {
    OrphanRoot,
    StrayDirectory,
    PrimaryArtifact,
    PreparationEntry,
    EmptyRoot,
}

impl StorageCandidateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OrphanRoot => "orphan_root",
            Self::StrayDirectory => "stray_directory",
            Self::PrimaryArtifact => "primary_artifact",
            Self::PreparationEntry => "preparation_entry",
            Self::EmptyRoot => "empty_root",
        }
    }
}
