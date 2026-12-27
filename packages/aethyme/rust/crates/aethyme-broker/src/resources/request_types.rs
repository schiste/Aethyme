//! What a caller asks the host resource store for.

use super::*;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceRequest {
    pub schema_version: u32,
    pub request_id: String,
    pub repository: String,
    /// Opaque digest. Absolute worktree paths are never persisted.
    pub worktree_fingerprint: String,
    pub run_id: String,
    pub ttl_seconds: u64,
    #[serde(default)]
    pub holder_pid: Option<u32>,
    pub resources: Vec<HostResourceRequirement>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceRequirement {
    pub key: String,
    #[serde(flatten)]
    pub resource: HostResourceKind,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostResourceKind {
    Namespace {
        prefix: String,
    },
    TcpPort {
        start: u16,
        end: u16,
    },
    Capacity {
        pool: String,
        units: u32,
        limit: u32,
        /// Opt-in: admit less of the pool while the host reports this kind
        /// of pressure. Absent means the declared limit always applies, and
        /// is not serialized, so existing request digests are unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pressure: Option<CapacityPressure>,
    },
    ExclusiveKey {
        name: String,
    },
}
