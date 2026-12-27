//! Managed-storage policies, claims and removal proofs.

use super::*;

/// Explicit per-repository, per-filesystem policy for the dormant managed
/// storage ledger. It does not constrain arbitrary child-process writes.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct ManagedStoragePolicy {
    /// Stable repository identity, never a worktree path.
    pub repository: String,
    /// Stable filesystem identity supplied by the caller.
    pub filesystem_id: String,
    /// Maximum measured bytes plus outstanding reservations.
    pub managed_cap_bytes: u64,
    /// Minimum free bytes to retain after outstanding reservations.
    pub free_reserve_bytes: u64,
}

/// A durable reservation request. root_identity is an opaque stable identity,
/// not a path. Claims have no PID lease or expiry.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct ManagedStorageClaimRequest {
    pub repository: String,
    pub filesystem_id: String,
    pub claim_id: String,
    pub materialization: String,
    pub root_identity: String,
    pub reserved_bytes: u64,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ManagedStorageClaimState {
    Reserved,
    Charged,
    Uncertain,
    CleanupPending,
    Released,
}

impl ManagedStorageClaimState {
    pub(super) fn parse(value: &str) -> Result<Self, HostResourceError> {
        match value {
            "reserved" => Ok(Self::Reserved),
            "charged" => Ok(Self::Charged),
            "uncertain" => Ok(Self::Uncertain),
            "cleanup_pending" => Ok(Self::CleanupPending),
            "released" => Ok(Self::Released),
            other => Err(HostResourceError::InvalidRequest(format!(
                "unknown managed storage claim state {other:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct ManagedStorageClaim {
    pub request: ManagedStorageClaimRequest,
    /// Exact explicit policy snapshot that admitted this reservation.
    pub policy: ManagedStoragePolicy,
    pub state: ManagedStorageClaimState,
    pub policy_digest: String,
    pub request_digest: String,
    pub measured_bytes: Option<u64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ManagedStorageLineage {
    pub(super) predecessor_claim_id: Option<String>,
    pub(super) baseline_bytes: u64,
    pub(super) root_instance_id: Option<String>,
    pub(super) superseded_by_claim_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct ManagedStorageMutationBaseline {
    pub(super) predecessor_claim_id: String,
    pub(super) measured_bytes: u64,
    pub(super) root_instance_id: String,
}

/// Creating a durable reservation is distinct from finding an existing
/// idempotency key. `Created` means this call inserted the reservation;
/// `Existing` is recovery status and must not be treated as permission to
/// repeat materialization.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) enum ManagedStorageReservationResult {
    Created(ManagedStorageClaim),
    Existing(ManagedStorageClaim),
}

/// Created only after the no-follow reclaimer verifies complete removal of
/// the exact pinned root instance recorded by the claim lineage.
#[derive(Debug, Clone)]
pub(crate) struct VerifiedManagedStorageRemoval {
    pub(super) repository: String,
    pub(super) filesystem_id: String,
    pub(super) claim_id: String,
    pub(super) root_identity: String,
    pub(super) root_instance_id: String,
    pub(super) receipt_digest: String,
}

#[allow(
    dead_code,
    reason = "managed preparation cleanup consumer remains disabled pending ownership qualification"
)]
impl VerifiedManagedStorageRemoval {
    #[expect(
        clippy::too_many_arguments,
        reason = "removal proof binds independent authority and identity fields explicitly"
    )]
    pub(super) fn after_complete_no_follow_removal(
        repository: String,
        filesystem_id: String,
        claim_id: String,
        root_identity: String,
        root_instance_id: Option<String>,
        receipt_digest: String,
        remaining_bytes: u64,
        complete: bool,
    ) -> Result<Self, HostResourceError> {
        validate_managed_storage_identifier("repository", &repository)?;
        validate_managed_storage_identifier("filesystem_id", &filesystem_id)?;
        validate_managed_storage_identifier("claim_id", &claim_id)?;
        validate_managed_storage_identifier("root_identity", &root_identity)?;
        let root_instance_id = root_instance_id.ok_or_else(|| {
            managed_storage_refusal(
                "managed_storage_removal_instance_missing",
                "release requires a pinned root instance; absent roots need a separate typed proof",
            )
        })?;
        validate_managed_storage_identifier("root_instance_id", &root_instance_id)?;
        validate_managed_storage_identifier("receipt_digest", &receipt_digest)?;
        if !complete || remaining_bytes != 0 {
            return Err(managed_storage_refusal(
                "managed_storage_removal_unverified",
                "release requires complete no-follow removal of the exact claim root",
            ));
        }
        Ok(Self {
            repository,
            filesystem_id,
            claim_id,
            root_identity,
            root_instance_id,
            receipt_digest,
        })
    }
}
