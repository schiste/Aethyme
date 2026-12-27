//! Leases, their state and the environment of a grant.

use super::*;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostLeaseState {
    Active,
    Quarantined,
    Released,
}

impl HostLeaseState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Quarantined => "quarantined",
            Self::Released => "released",
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self, HostResourceError> {
        match value {
            "active" => Ok(Self::Active),
            "quarantined" => Ok(Self::Quarantined),
            "released" => Ok(Self::Released),
            _ => Err(HostResourceError::InvalidRequest(format!(
                "invalid stored state {value:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceAllocation {
    pub key: String,
    pub kind: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity_limit: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceLease {
    pub lease_id: String,
    pub request_id: String,
    pub repository: String,
    pub worktree_fingerprint: String,
    pub run_id: String,
    pub generation: u64,
    pub state: HostLeaseState,
    pub holder_pid: Option<u32>,
    pub created_at: i64,
    pub expires_at: i64,
    pub released_at: Option<i64>,
    pub allocations: Vec<HostResourceAllocation>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceGrant {
    pub lease: HostResourceLease,
    /// Capability for renew/release; inventory and reports never include it.
    pub ownership_token: String,
}

impl HostResourceGrant {
    pub fn environment(&self) -> BTreeMap<String, String> {
        let mut values = BTreeMap::from([
            (
                "AETHYME_RESOURCE_LEASE_ID".into(),
                self.lease.lease_id.clone(),
            ),
            (
                "AETHYME_RESOURCE_GENERATION".into(),
                self.lease.generation.to_string(),
            ),
        ]);
        for allocation in &self.lease.allocations {
            values.insert(
                resource_environment_key(&allocation.key),
                allocation.value.clone(),
            );
        }
        values
    }
}
