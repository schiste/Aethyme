//! Customizations, resolutions and tree changes.

use super::*;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryResolutionChoice {
    Unresolved,
    Preserve,
    Merge,
    Replace,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RepositoryResolution {
    pub path: String,
    pub choice: RepositoryResolutionChoice,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryCustomizationClassification {
    Missing,
    ManagedBlock,
    KnownGenerated,
    Customized,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RepositoryCustomization {
    pub path: String,
    pub classification: RepositoryCustomizationClassification,
    pub resolution: Option<RepositoryResolutionChoice>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RepositoryResolutionFile {
    pub(super) schema_version: u32,
    pub(super) resolutions: BTreeMap<String, RepositoryResolutionChoice>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryTreeAction {
    Create,
    Update,
    Delete,
    Unchanged,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryPathOwnership {
    AethymeOwned,
    ManagedBlock,
    RepositoryOwned,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepositoryTreeChange {
    pub path: String,
    pub action: RepositoryTreeAction,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    pub file_mode: Option<String>,
    pub ownership: RepositoryPathOwnership,
    pub requires_resolution: bool,
}
