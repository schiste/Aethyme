//! The binding row and the evidence used to write it.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RepositoryWorktreeBinding {
    #[serde(skip)]
    pub binding_id: i64,
    #[serde(skip)]
    pub repository_uuid: Option<String>,
    pub state: RepositoryWorktreeBindingState,
    pub origin: Option<RepositoryWorktreeBindingOrigin>,
    pub repository_root: Option<PathBuf>,
    pub git_common_dir: Option<PathBuf>,
    pub repository_key: Option<String>,
    pub broker_db_path: Option<PathBuf>,
    pub bootstrap_nonce: Option<String>,
    pub worktree_root: Option<PathBuf>,
    pub root_layout: Option<RepositoryWorktreeRootLayout>,
    pub root_source: Option<WorktreeRootSource>,
    pub reservation_digest: Option<String>,
    pub parent_identity_json: Option<String>,
    pub worktree_identity_json: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RepositoryWorktreeBindingOrigin {
    Legacy,
    Fresh,
}

impl RepositoryWorktreeBindingOrigin {
    pub(super) fn parse(value: &str) -> Result<Self, BrokerError> {
        match value {
            "legacy" => Ok(Self::Legacy),
            "fresh" => Ok(Self::Fresh),
            _ => Err(invalid_binding(format!("unknown binding origin {value:?}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepositoryRootIdentity {
    pub repository_root: PathBuf,
    pub git_common_dir: PathBuf,
    pub repository_key: String,
    pub broker_db_path: PathBuf,
    pub bootstrap_nonce: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FreshRepositoryRootReservation {
    pub identity: RepositoryRootIdentity,
    pub worktree_root: PathBuf,
    pub layout: RepositoryWorktreeRootLayout,
    pub source: WorktreeRootSource,
    pub reservation_digest: String,
    pub parent_identity_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LegacyRepositoryRootConfirmation {
    pub repository_root: PathBuf,
    pub git_common_dir: PathBuf,
    pub repository_key: String,
    pub broker_db_path: PathBuf,
    pub worktree_root: PathBuf,
    pub layout: RepositoryWorktreeRootLayout,
    pub source: WorktreeRootSource,
    pub plan_digest: String,
    pub confirmed_digest: String,
    pub parent_identity_json: String,
    pub worktree_identity_json: String,
}
