//! The debt of one rotation and its fresh stage records.

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RotationDebt {
    pub(super) schema: String,
    pub(super) version: u8,
    pub(super) repository: String,
    pub(super) transaction: String,
    pub(super) cache_root: DirectoryIdentity,
    pub(super) original_store: DirectoryIdentity,
    pub(super) retired_component: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) enum FreshStageSource {
    CanonicalOriginal,
    RetiredOriginal,
    LegacyAdoption,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct FreshStageIntent {
    pub(super) schema: String,
    pub(super) version: u8,
    pub(super) debt: RotationDebt,
    pub(super) source: FreshStageSource,
    pub(super) adopted_identity: Option<DirectoryIdentity>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct FreshStageProof {
    pub(super) schema: String,
    pub(super) version: u8,
    pub(super) debt: RotationDebt,
    pub(super) source: FreshStageSource,
    pub(super) fresh_store: DirectoryIdentity,
}
