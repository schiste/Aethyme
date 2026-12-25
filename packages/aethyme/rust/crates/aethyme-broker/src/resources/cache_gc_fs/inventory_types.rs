//! What an inventory and a removal report.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CacheFsIdentity {
    pub device: u64,
    pub inode: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct BuildEntry {
    pub repository: String,
    pub component: String,
    pub digest: String,
    pub bytes: u64,
    pub inodes: u64,
    pub last_used_at_ms: Option<i64>,
    pub key: Option<String>,
    pub identity: CacheFsIdentity,
    pub path: PathBuf,
}

#[derive(Debug)]
pub(crate) struct TemplateEntry {
    pub repository: String,
    pub component: String,
    pub marker_name: String,
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub parent_identity: CacheFsIdentity,
    pub identity: CacheFsIdentity,
}

#[derive(Debug)]
pub(crate) struct CacheInventory {
    pub cache_root: PathBuf,
    pub cache_identity: CacheFsIdentity,
    pub host_total_bytes: u64,
    pub builds: Vec<BuildEntry>,
    pub templates: Vec<TemplateEntry>,
    pub templates_by_repository: std::collections::BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeleteOutcome {
    Removed,
    Gone,
}
