//! Transaction plans and the rollback journal.

use super::*;

#[derive(Clone)]
pub(crate) struct ProposedOutput {
    pub(crate) path: String,
    pub(crate) action: RepositoryTreeAction,
    pub(crate) bytes: Option<Vec<u8>>,
    pub(crate) file_mode: Option<String>,
}

pub(crate) struct RepositoryTransactionPlan<'a> {
    pub(crate) plan_digest: &'a str,
    pub(crate) repository_head: &'a str,
    pub(crate) existing_managed_state_digest: &'a str,
    pub(crate) mode: RepositoryMode,
    pub(crate) marker_path: Option<&'a str>,
    pub(crate) recovery_command: &'a str,
    pub(crate) require_reviewed_before_state: bool,
    pub(crate) changes: &'a [RepositoryTreeChange],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct UpgradeRollbackJournal {
    pub(super) schema_version: u32,
    pub(super) plan_digest: String,
    pub(super) repository_head: String,
    pub(super) existing_managed_state_digest: String,
    pub(super) mode: RepositoryMode,
    #[serde(default)]
    pub(super) marker_path: Option<String>,
    #[serde(default = "default_recovery_command")]
    pub(super) recovery_command: String,
    pub(super) entries: Vec<UpgradeRollbackEntry>,
}

fn default_recovery_command() -> String {
    "aethyme upgrade recover".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct UpgradeRollbackEntry {
    pub(super) path: String,
    pub(super) action: RepositoryTreeAction,
    pub(super) before: Option<UpgradeBackup>,
    pub(super) after_sha256: Option<String>,
    pub(super) after_mode: Option<String>,
    pub(super) replacement_path: Option<String>,
    pub(super) tombstone_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct UpgradeBackup {
    pub(super) sha256: String,
    pub(super) file_mode: String,
    pub(super) bytes: Vec<u8>,
}
