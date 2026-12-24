//! Managed-storage owners, permits and inventory receipts.

use super::*;

/// A new reservation grants one materialization attempt. Existing rows are
/// returned as status and never grant another attempt.
#[derive(Debug)]
#[allow(
    dead_code,
    reason = "admission payloads are consumed only by the disabled managed preparation producer"
)]
pub(crate) enum ManagedStorageAdmission {
    Materialize(ManagedStorageGrowthPermit),
    Existing(ManagedStorageClaim),
}

/// Capability for one newly inserted durable claim. It is not cloneable and is
/// consumed by either reconciliation or uncertainty recording.
#[derive(Debug)]
pub(crate) struct ManagedStorageGrowthPermit {
    pub(super) request: ManagedStorageClaimRequest,
    pub(super) lease_id: String,
    pub(super) generation: u64,
}

/// Holds the exact preparation-cache exclusive lease while a finite tree is
/// admitted, inventoried, and settled. Dropping without finish deliberately
/// leaves the durable host lease to expire; it does not silently report a
/// successful release.
pub(crate) struct ManagedStorageOwner<'a> {
    pub(super) coordinator: &'a mut HostResourceCoordinator,
    pub(super) grant: HostResourceGrant,
    pub(super) repository: String,
    pub(super) root: RootBinding,
    pub(super) ttl_seconds: u64,
}

/// A bounded collection of existing materialization roots under one
/// repository's preparation-cache directory. It preserves the single-root
/// path domain and does not resolve profile selectors or arbitrary worktree
/// paths. Roots are ordered by their path-derived identity, and duplicate
/// identities are refused rather than silently collapsed.
///
/// Capturing these bindings does not make later scans an atomic filesystem
/// snapshot or fence writers outside the cooperative broker lease.
#[allow(
    dead_code,
    reason = "root-set inventory is the staged foundation for managed profile adoption"
)]
#[derive(Debug)]
pub(crate) struct ManagedStorageRootSetBinding {
    pub(super) repository: String,
    pub(super) roots: Vec<RootBinding>,
    pub(super) digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "root-set inventory receipts are consumed by the staged managed profile path"
)]
pub(crate) struct ManagedStorageRootInventoryReceipt {
    pub(super) materialization: String,
    pub(super) filesystem_id: String,
    pub(super) root_identity: String,
    pub(super) root_instance_id: String,
    pub(super) allocated_bytes: u64,
    pub(super) entry_count: usize,
    pub(super) inventory_digest: String,
}

/// Aggregate receipt for sequential observations of a bounded root set.
///
/// The scanner completes one root before starting the next while retaining one
/// preparation-cache lease. This is not an atomic filesystem snapshot: the
/// lease coordinates broker writers for that cache, but does not exclude
/// non-broker writers or changes between per-root observations. A caller must
/// revalidate identities at a later mutation boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "root-set inventory receipts are consumed by the staged managed profile path"
)]
pub(crate) struct CompleteManagedStorageRootSetInventory {
    pub(super) repository: String,
    pub(super) root_set_digest: String,
    pub(super) lease_id: String,
    pub(super) generation: u64,
    pub(super) roots: Vec<ManagedStorageRootInventoryReceipt>,
    pub(super) allocated_bytes: u64,
    pub(super) entry_count: usize,
    pub(super) inventory_digest: String,
}

#[derive(Debug)]
#[allow(
    dead_code,
    reason = "root-set inventory polling is consumed by the staged managed profile path"
)]
pub(crate) enum ManagedStorageRootSetInventoryPoll {
    Pending,
    Complete(CompleteManagedStorageRootSetInventory),
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(
    dead_code,
    reason = "root-set inventory polling is consumed by the staged managed profile path"
)]
pub(crate) struct ManagedStorageRootSetInventoryScan<'a> {
    pub(super) binding: &'a ManagedStorageRootSetBinding,
    pub(super) lease_id: String,
    pub(super) generation: u64,
    pub(super) next_root: usize,
    pub(super) current: Option<InventoryScan<'a>>,
    pub(super) receipts: Vec<ManagedStorageRootInventoryReceipt>,
    pub(super) failed: bool,
    pub(super) finished: bool,
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[allow(
    dead_code,
    reason = "root-set inventory polling is consumed by the staged managed profile path"
)]
pub(crate) struct ManagedStorageRootSetInventoryScan<'a> {
    pub(super) _binding: std::marker::PhantomData<&'a ManagedStorageRootSetBinding>,
}
