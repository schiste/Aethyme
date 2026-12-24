//! Bounded, no-follow inventory receipts for one finite broker-owned tree.
//!
//! This scanner reports OS-reported allocated blocks while the caller holds
//! the exact preparation-cache exclusive key. It is a bounded cooperative
//! accounting input, not a filesystem quota, exact physical-extent measure,
//! or constraint on non-broker writers.

use super::{
    HostLeaseState, HostResourceCoordinator, HostResourceError, HostResourceGrant,
    HostResourceLease, ManagedStorageClaim, ManagedStorageClaimRequest,
    ManagedStorageReservationResult, managed_storage_refusal,
    validate_managed_storage_claim_request,
};
pub(super) use core::PinnedManagedStorageRoot as RootBinding;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(super) use core::TreeInventory;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) use core::{InventoryScan, InventoryScanPoll, ScanLimits};
use sha2::{Digest, Sha256};
use std::path::Path;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
use std::path::PathBuf;
use std::time::Duration;

mod binding;
mod binding_digest;
mod complete;
#[path = "managed_storage_inventory_core.rs"]
pub(super) mod core;
mod directories;
mod errno;
mod errors;
mod filesystem;
mod identity;
mod owner;
mod owner_checks;
mod receipt_build;
mod receipt_totals;
mod receipts;
mod reserve;
mod root_set_scan;
mod root_set_unsupported;
mod set_receipts;
mod set_totals;
mod settle;
mod stat;
mod types;

use binding_digest::root_set_binding_digest;
use binding_digest::update_root_set_hash_component;
use binding_digest::validate_unique_root_instance;
use complete::CompleteManagedStorageInventory;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use complete::scan_complete;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use complete::scan_complete;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use directories::open_absolute_directory_nofollow;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use directories::openat_directory;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use directories::openat_regular;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use errno::get_errno;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use errno::set_errno;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use errors::io_failure;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use errors::scan_refusal;
use filesystem::filesystem_identity;
use filesystem::validate_lower_hex_identifier;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use identity::device_id;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use identity::ensure_same_identity;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use identity::parse_filesystem_identity;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use identity::same_identity;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use stat::cstring_from_os;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use stat::file_type;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use stat::fstat;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use stat::stat_at;
pub(crate) use types::CompleteManagedStorageRootSetInventory;
pub(crate) use types::ManagedStorageAdmission;
pub(crate) use types::ManagedStorageGrowthPermit;
pub(crate) use types::ManagedStorageOwner;
pub(crate) use types::ManagedStorageRootInventoryReceipt;
pub(crate) use types::ManagedStorageRootSetBinding;
pub(crate) use types::ManagedStorageRootSetInventoryPoll;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use types::ManagedStorageRootSetInventoryScan;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) use types::ManagedStorageRootSetInventoryScan;

const OWNER_TTL_MIN_SECONDS: u64 = 15;

const OWNER_TTL_MAX_SECONDS: u64 = 86_400;

const SCAN_MAX_ENTRIES: usize = 100_000;

const SCAN_MAX_DEPTH: usize = 64;

const SCAN_MAX_DURATION: Duration = Duration::from_secs(3);

const ROOT_SET_MAX_ROOTS: usize = 32;

const ROOT_SET_MAX_POLL_WORK: usize = 512;

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::resources::{
        HostResourceKind, HostResourceRequest, HostResourceRequirement, ManagedStoragePolicy,
        VerifiedManagedStorageRemoval, load_managed_storage_lineage, managed_storage_i64,
    };
    use rusqlite::params;
    use sha2::{Digest, Sha256};
    use std::collections::HashSet;
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    const REPOSITORY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const MATERIALIZATION: &str = "bbbbbbbbbbbb";

    struct Fixture {
        _temp: tempfile::TempDir,
        database: PathBuf,
        preparation_cache_root: PathBuf,
        repository_root: PathBuf,
        materialization_root: PathBuf,
        repository: String,
        materialization: String,
        filesystem_id: String,
        root_identity: String,
        lease_request: HostResourceRequest,
        coordinator: HostResourceCoordinator,
    }

    impl Fixture {
        fn new() -> Self {
            Self::with_resources(vec![preparation_requirement(REPOSITORY)])
        }

        fn with_resources(resources: Vec<HostResourceRequirement>) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let preparation_cache_root = temp.path().join("preparation-cache");
            let repository_root = preparation_cache_root.join(REPOSITORY);
            let materialization_root = repository_root.join(MATERIALIZATION);
            std::fs::create_dir_all(&repository_root).unwrap();

            let binding =
                RootBinding::new(&preparation_cache_root, REPOSITORY, MATERIALIZATION).unwrap();
            let filesystem_id = binding.filesystem_id().to_owned();
            let root_identity = binding.root_identity().to_owned();
            let database = temp.path().join("host-resources.db");
            let mut coordinator = HostResourceCoordinator::open(&database).unwrap();
            coordinator
                .set_managed_storage_policy(&ManagedStoragePolicy {
                    repository: REPOSITORY.into(),
                    filesystem_id: filesystem_id.clone(),
                    managed_cap_bytes: 1_000_000_000,
                    free_reserve_bytes: 0,
                })
                .unwrap();

            let lease_request = HostResourceRequest {
                schema_version: crate::resources::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
                request_id: "managed-storage-owner-lease".into(),
                repository: REPOSITORY.into(),
                worktree_fingerprint: "fixture-worktree".into(),
                run_id: "managed-storage-owner-run".into(),
                ttl_seconds: 60,
                holder_pid: Some(std::process::id()),
                resources,
            };

            Self {
                _temp: temp,
                database,
                preparation_cache_root,
                repository_root,
                materialization_root,
                repository: REPOSITORY.into(),
                materialization: MATERIALIZATION.into(),
                filesystem_id,
                root_identity,
                lease_request,
                coordinator,
            }
        }

        fn owner(&mut self) -> Result<ManagedStorageOwner<'_>, HostResourceError> {
            let grant = self.coordinator.acquire(&self.lease_request)?;
            let repository = self.repository.clone();
            let cache_root = self.preparation_cache_root.clone();
            let materialization = self.materialization.clone();
            self.coordinator.begin_managed_storage_owner(
                grant,
                &repository,
                &cache_root,
                &materialization,
                60,
            )
        }

        fn root_set_owner(
            &mut self,
            binding: &ManagedStorageRootSetBinding,
        ) -> Result<ManagedStorageOwner<'_>, HostResourceError> {
            let grant = self.coordinator.acquire(&self.lease_request)?;
            let repository = self.repository.clone();
            let cache_root = self.preparation_cache_root.clone();
            self.coordinator.begin_managed_storage_root_set_owner(
                grant,
                &repository,
                &cache_root,
                binding,
                60,
            )
        }

        fn claim(&self, claim_id: &str, reserved_bytes: u64) -> ManagedStorageClaimRequest {
            ManagedStorageClaimRequest {
                repository: self.repository.clone(),
                filesystem_id: self.filesystem_id.clone(),
                claim_id: claim_id.into(),
                materialization: self.materialization.clone(),
                root_identity: self.root_identity.clone(),
                reserved_bytes,
            }
        }
    }

    fn preparation_requirement(repository: &str) -> HostResourceRequirement {
        HostResourceRequirement {
            key: "preparation_cache".into(),
            resource: HostResourceKind::ExclusiveKey {
                name: crate::preparation::preparation_cache_lease_name(repository),
            },
        }
    }

    fn extra_requirement() -> HostResourceRequirement {
        HostResourceRequirement {
            key: "other_cache".into(),
            resource: HostResourceKind::ExclusiveKey {
                name: "some-other-cache".into(),
            },
        }
    }

    fn conflict_code(error: &HostResourceError) -> Option<&str> {
        match error {
            HostResourceError::Conflict { code, .. } => Some(code),
            _ => None,
        }
    }

    fn expect_permit(admission: ManagedStorageAdmission) -> ManagedStorageGrowthPermit {
        match admission {
            ManagedStorageAdmission::Materialize(permit) => permit,
            ManagedStorageAdmission::Existing(claim) => {
                panic!("expected a new materialization permit, got {claim:?}")
            }
        }
    }

    fn run_inventory_scan(
        root: &RootBinding,
        limits: ScanLimits,
        work_budget: usize,
    ) -> Result<TreeInventory, HostResourceError> {
        let mut scan = InventoryScan::begin(root, limits)?;
        loop {
            match scan.poll(work_budget)? {
                InventoryScanPoll::Pending => {}
                InventoryScanPoll::Complete(inventory) => return Ok(inventory),
            }
        }
    }

    fn capture_root_set(
        fixture: &Fixture,
        materializations: &[&str],
    ) -> ManagedStorageRootSetBinding {
        let materializations = materializations
            .iter()
            .map(|materialization| (*materialization).to_owned())
            .collect::<Vec<_>>();
        ManagedStorageRootSetBinding::capture(
            &fixture.preparation_cache_root,
            &fixture.repository,
            &materializations,
        )
        .unwrap()
    }

    fn scan_root_set(
        owner: &mut ManagedStorageOwner<'_>,
        binding: &ManagedStorageRootSetBinding,
        work_budget: usize,
    ) -> Result<CompleteManagedStorageRootSetInventory, HostResourceError> {
        let mut scan = owner.begin_root_set_inventory_scan(binding)?;
        loop {
            match owner.poll_root_set_inventory_scan(&mut scan, work_budget)? {
                ManagedStorageRootSetInventoryPoll::Pending => {}
                ManagedStorageRootSetInventoryPoll::Complete(receipt) => return Ok(receipt),
            }
        }
    }

    fn expected_fixed_tree_inventory(
        root: &RootBinding,
    ) -> (u64, Option<String>, usize, String, bool) {
        let parent_fd = open_absolute_directory_nofollow(root.parent()).unwrap();
        let root_name = cstring_from_os(root.leaf()).unwrap();
        let root_path = root.parent().join(root.leaf());
        let root_fd = openat_directory(parent_fd.as_raw_fd(), &root_name, &root_path).unwrap();
        let root_stat = fstat(root_fd.as_raw_fd(), &root_path).unwrap();

        let nested_name = CString::new("nested").unwrap();
        let nested_path = root_path.join("nested");
        let nested_fd = openat_directory(root_fd.as_raw_fd(), &nested_name, &nested_path).unwrap();
        let nested_stat = fstat(nested_fd.as_raw_fd(), &nested_path).unwrap();
        let a_file_name = CString::new("a-file").unwrap();
        let a_file_stat = stat_at(
            nested_fd.as_raw_fd(),
            &a_file_name,
            libc::AT_SYMLINK_NOFOLLOW,
        )
        .unwrap();
        let z_file_name = CString::new("z-file").unwrap();
        let z_file_stat =
            stat_at(root_fd.as_raw_fd(), &z_file_name, libc::AT_SYMLINK_NOFOLLOW).unwrap();

        // This is the fixed bytewise depth-first receipt order for the tiny
        // fixture: root directory, nested directory, nested file, root file.
        let mut entry_hash = Sha256::new();
        let mut seen_inodes = HashSet::new();
        let mut allocated_bytes = 0_u64;
        let mut entry_count = 0_usize;
        for (stat, name) in [
            (&root_stat, &b"."[..]),
            (&nested_stat, &b"."[..]),
            (&a_file_stat, &b"a-file"[..]),
            (&z_file_stat, &b"z-file"[..]),
        ] {
            if seen_inodes.insert((device_id(stat), stat.st_ino)) {
                let blocks = u64::try_from(stat.st_blocks).unwrap();
                allocated_bytes += blocks * 512;
            }
            entry_count += 1;
            entry_hash.update((name.len() as u64).to_le_bytes());
            entry_hash.update(name);
            entry_hash.update(device_id(stat).to_le_bytes());
            entry_hash.update(stat.st_ino.to_le_bytes());
            entry_hash.update((stat.st_mode as u64).to_le_bytes());
            entry_hash.update(stat.st_size.to_le_bytes());
            entry_hash.update(stat.st_blocks.to_le_bytes());
        }
        let root_instance_id = Some(format!(
            "unix-inode-v1:{}:{}",
            root_stat.st_dev, root_stat.st_ino
        ));
        let mut receipt_hash = entry_hash;
        receipt_hash.update(root.parent().as_os_str().as_bytes());
        receipt_hash.update(root.leaf().as_bytes());
        receipt_hash.update(allocated_bytes.to_le_bytes());
        receipt_hash.update((entry_count as u64).to_le_bytes());
        receipt_hash.update(root_instance_id.as_ref().unwrap().as_bytes());
        (
            allocated_bytes,
            root_instance_id,
            entry_count,
            format!("{:x}", receipt_hash.finalize()),
            true,
        )
    }

    #[test]
    fn managed_storage_owner_requires_only_the_exact_preparation_lease() {
        let cases = [
            vec![extra_requirement()],
            vec![preparation_requirement(REPOSITORY), extra_requirement()],
        ];
        for resources in cases {
            let mut fixture = Fixture::with_resources(resources);
            let result = fixture.owner();
            let error = match result {
                Err(error) => error,
                Ok(owner) => {
                    drop(owner);
                    panic!("wrong or mixed lease unexpectedly created an owner")
                }
            };
            assert_eq!(
                conflict_code(&error),
                Some("managed_storage_owner_missing"),
                "unexpected owner rejection: {error:?}"
            );
        }
    }

    #[test]
    fn managed_storage_owner_refuses_an_absent_repository_parent() {
        let temp = tempfile::tempdir().unwrap();
        let cache_root = temp.path().join("preparation-cache");
        std::fs::create_dir(&cache_root).unwrap();
        let error = RootBinding::new(&cache_root, REPOSITORY, MATERIALIZATION).unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_repository_root_missing"),
            "unexpected absent-parent result: {error:?}"
        );
    }

    #[test]
    fn managed_storage_owner_rejects_repository_root_replacement_before_reserving() {
        let mut fixture = Fixture::new();
        let repository_root = fixture.repository_root.clone();
        let old_root = fixture._temp.path().join("repository-cache-old");
        let outside = fixture._temp.path().join("outside-repository");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("payload"), b"must remain outside inventory").unwrap();
        let request = fixture.claim("replaced-parent", 4096);
        let repository = fixture.repository.clone();
        let filesystem_id = fixture.filesystem_id.clone();
        let mut owner = fixture.owner().unwrap();

        std::fs::rename(&repository_root, &old_root).unwrap();
        symlink(&outside, &repository_root).unwrap();
        let error = owner.reserve(&request).unwrap_err();
        assert!(
            conflict_code(&error).is_some() || matches!(error, HostResourceError::Io { .. }),
            "repository-root replacement must fail closed: {error:?}"
        );
        assert!(
            owner
                .coordinator
                .managed_storage_claim(&repository, &filesystem_id, &request.claim_id)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            std::fs::read(outside.join("payload")).unwrap(),
            b"must remain outside inventory"
        );
    }

    #[test]
    fn managed_storage_root_symlink_replacement_keeps_reservation_unsettled() {
        let mut fixture = Fixture::new();
        let root = fixture.materialization_root.clone();
        let external = fixture._temp.path().join("external-root");
        std::fs::create_dir(&external).unwrap();
        std::fs::write(external.join("payload"), b"outside").unwrap();
        let request = fixture.claim("root-symlink", 4096);
        let repository = fixture.repository.clone();
        let filesystem_id = fixture.filesystem_id.clone();
        let mut owner = fixture.owner().unwrap();
        let permit = expect_permit(owner.reserve(&request).unwrap());

        symlink(&external, &root).unwrap();
        assert!(owner.reconcile_new(permit).is_err());
        assert_eq!(std::fs::read(external.join("payload")).unwrap(), b"outside");
        let claim = owner
            .coordinator
            .managed_storage_claim(&repository, &filesystem_id, &request.claim_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            claim.state,
            crate::resources::ManagedStorageClaimState::Reserved
        );
        assert!(matches!(
            owner.reserve(&request).unwrap(),
            ManagedStorageAdmission::Existing(existing)
                if existing.state == crate::resources::ManagedStorageClaimState::Reserved
        ));
    }

    #[test]
    fn existing_untracked_root_is_not_adopted_by_lineage_backfill() {
        let mut fixture = Fixture::new();
        let request = fixture.claim("untracked-existing", 16 * 1024);
        std::fs::create_dir(&fixture.materialization_root).unwrap();
        std::fs::write(fixture.materialization_root.join("legacy"), b"legacy bytes").unwrap();
        let repository = fixture.repository.clone();
        let filesystem_id = fixture.filesystem_id.clone();
        let mut owner = fixture.owner().unwrap();

        let reserve_error = owner.reserve(&request).unwrap_err();
        assert_eq!(
            conflict_code(&reserve_error),
            Some("managed_storage_root_not_fresh")
        );
        let backfill_error = owner
            .backfill_current_charge(&request.claim_id)
            .unwrap_err();
        assert_eq!(
            conflict_code(&backfill_error),
            Some("managed_storage_claim_missing")
        );
        assert!(
            owner
                .coordinator
                .managed_storage_claim(&repository, &filesystem_id, &request.claim_id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn charged_root_mutation_backfills_then_swaps_charge_and_gc_releases_the_chain() {
        let mut fixture = Fixture::new();
        let first = fixture.claim("first-charge", 1_000_000);
        let second = fixture.claim("second-epoch", 64 * 1024);
        let root = fixture.materialization_root.clone();
        let repository = fixture.repository.clone();
        let filesystem_id = fixture.filesystem_id.clone();
        let root_identity = fixture.root_identity.clone();
        let mut owner = fixture.owner().unwrap();
        let first_permit = expect_permit(owner.reserve(&first).unwrap());
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("base"), vec![1_u8; 4_096]).unwrap();
        let first_charged = owner.reconcile_new(first_permit).unwrap();
        let first_bytes = first_charged.measured_bytes.unwrap();
        assert!(first_bytes > 0);

        // A migrated v1 charge has no root-generation record. Backfill only
        // after a complete scan matches the exact persisted byte count.
        owner
            .coordinator
            .conn
            .execute(
                "DELETE FROM managed_storage_claim_lineage WHERE repository=?1
                 AND filesystem_id=?2 AND claim_id=?3",
                params![repository, filesystem_id, first.claim_id],
            )
            .unwrap();
        owner.backfill_current_charge(&first.claim_id).unwrap();

        let second_permit = match owner.reserve_mutation(&second, &first.claim_id).unwrap() {
            ManagedStorageAdmission::Materialize(permit) => permit,
            ManagedStorageAdmission::Existing(claim) => {
                panic!("new mutation unexpectedly returned status: {claim:?}")
            }
        };
        std::fs::write(root.join("growth"), vec![2_u8; 8_192]).unwrap();
        let second_charged = owner.reconcile_new(second_permit).unwrap();
        let second_bytes = second_charged.measured_bytes.unwrap();
        assert!(second_bytes > first_bytes);
        let first_lineage = load_managed_storage_lineage(
            &owner.coordinator.conn,
            &repository,
            &filesystem_id,
            &first.claim_id,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            first_lineage.superseded_by_claim_id.as_deref(),
            Some(second.claim_id.as_str())
        );
        let second_lineage = load_managed_storage_lineage(
            &owner.coordinator.conn,
            &repository,
            &filesystem_id,
            &second.claim_id,
        )
        .unwrap()
        .unwrap();
        let root_instance_id = second_lineage
            .root_instance_id
            .clone()
            .expect("present root should have a pinned instance");
        let second_baseline = second_lineage.baseline_bytes;

        let cleanup = owner
            .coordinator
            .mark_managed_storage_cleanup_pending(&second)
            .unwrap();
        assert_eq!(
            cleanup.state,
            crate::resources::ManagedStorageClaimState::CleanupPending
        );
        let receipt = VerifiedManagedStorageRemoval::after_complete_no_follow_removal(
            repository.clone(),
            filesystem_id.clone(),
            second.claim_id.clone(),
            root_identity,
            Some(root_instance_id.clone()),
            "complete-chain-removal".into(),
            0,
            true,
        )
        .unwrap();
        owner
            .coordinator
            .conn
            .execute(
                "UPDATE managed_storage_claim_lineage SET baseline_bytes=?4
                 WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
                params![
                    repository,
                    filesystem_id,
                    second.claim_id,
                    managed_storage_i64("baseline_bytes", second_baseline + 1).unwrap()
                ],
            )
            .unwrap();
        let inconsistent = owner
            .coordinator
            .release_managed_storage_claim(&receipt)
            .unwrap_err();
        assert_eq!(
            conflict_code(&inconsistent),
            Some("managed_storage_lineage_invalid")
        );
        for (claim_id, expected_state) in [
            (
                &first.claim_id,
                crate::resources::ManagedStorageClaimState::Charged,
            ),
            (
                &second.claim_id,
                crate::resources::ManagedStorageClaimState::CleanupPending,
            ),
        ] {
            let unchanged = owner
                .coordinator
                .managed_storage_claim(&repository, &filesystem_id, claim_id)
                .unwrap()
                .unwrap();
            assert_eq!(unchanged.state, expected_state);
        }
        owner
            .coordinator
            .conn
            .execute(
                "UPDATE managed_storage_claim_lineage SET baseline_bytes=?4
                 WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
                params![repository, filesystem_id, second.claim_id, second_baseline],
            )
            .unwrap();
        owner
            .coordinator
            .conn
            .execute(
                "UPDATE managed_storage_claim_lineage SET root_instance_id=?4
                 WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
                params![
                    repository,
                    filesystem_id,
                    first.claim_id,
                    "mismatched-instance"
                ],
            )
            .unwrap();
        let inconsistent_instance = owner
            .coordinator
            .release_managed_storage_claim(&receipt)
            .unwrap_err();
        assert_eq!(
            conflict_code(&inconsistent_instance),
            Some("managed_storage_lineage_invalid")
        );
        for (claim_id, expected_state) in [
            (
                &first.claim_id,
                crate::resources::ManagedStorageClaimState::Charged,
            ),
            (
                &second.claim_id,
                crate::resources::ManagedStorageClaimState::CleanupPending,
            ),
        ] {
            let unchanged = owner
                .coordinator
                .managed_storage_claim(&repository, &filesystem_id, claim_id)
                .unwrap()
                .unwrap();
            assert_eq!(unchanged.state, expected_state);
        }
        owner
            .coordinator
            .conn
            .execute(
                "UPDATE managed_storage_claim_lineage SET root_instance_id=?4
                 WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
                params![repository, filesystem_id, first.claim_id, root_instance_id],
            )
            .unwrap();
        owner
            .coordinator
            .release_managed_storage_claim(&receipt)
            .unwrap();
        for claim_id in [&first.claim_id, &second.claim_id] {
            let claim = owner
                .coordinator
                .managed_storage_claim(&repository, &filesystem_id, claim_id)
                .unwrap()
                .unwrap();
            assert_eq!(
                claim.state,
                crate::resources::ManagedStorageClaimState::Released
            );
        }
    }

    #[test]
    fn mutation_requires_exact_baseline_and_does_not_double_count_superseded_charge() {
        let mut fixture = Fixture::new();
        let first = fixture.claim("mutation-first", 1_000_000);
        let second = fixture.claim("mutation-second", 64 * 1024);
        let third = fixture.claim("mutation-third", 1);
        let root = fixture.materialization_root.clone();
        let repository = fixture.repository.clone();
        let filesystem_id = fixture.filesystem_id.clone();
        let mut owner = fixture.owner().unwrap();
        let first_permit = expect_permit(owner.reserve(&first).unwrap());
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("base"), vec![3_u8; 4_096]).unwrap();
        let first_charged = owner.reconcile_new(first_permit).unwrap();

        std::fs::write(root.join("external-growth"), vec![4_u8; 4_096]).unwrap();
        let error = owner
            .reserve_mutation(&second, &first.claim_id)
            .unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_mutation_baseline_changed")
        );
        assert!(
            owner
                .coordinator
                .managed_storage_claim(&repository, &filesystem_id, &second.claim_id)
                .unwrap()
                .is_none()
        );
        std::fs::remove_file(root.join("external-growth")).unwrap();

        let second_permit = match owner.reserve_mutation(&second, &first.claim_id).unwrap() {
            ManagedStorageAdmission::Materialize(permit) => permit,
            ManagedStorageAdmission::Existing(claim) => {
                panic!("new mutation unexpectedly returned status: {claim:?}")
            }
        };
        std::fs::write(root.join("growth"), vec![5_u8; 8_192]).unwrap();
        let second_charged = owner.reconcile_new(second_permit).unwrap();
        let second_bytes = second_charged.measured_bytes.unwrap();
        assert!(second_bytes > first_charged.measured_bytes.unwrap());

        // If the superseded first charge were counted again, this exact cap
        // would reject a one-byte next epoch. The current root alone fits.
        owner
            .coordinator
            .set_managed_storage_policy(&ManagedStoragePolicy {
                repository: repository.clone(),
                filesystem_id: filesystem_id.clone(),
                managed_cap_bytes: second_bytes + 1,
                free_reserve_bytes: 0,
            })
            .unwrap();
        let self_predecessor = owner.reserve_mutation(&third, &third.claim_id).unwrap_err();
        assert_eq!(
            conflict_code(&self_predecessor),
            Some("managed_storage_self_predecessor")
        );
        assert!(matches!(
            owner.reserve_mutation(&third, &second.claim_id).unwrap(),
            ManagedStorageAdmission::Materialize(_)
        ));
    }

    #[test]
    fn restarted_mutation_reconciles_pending_claim_without_replaying_write() {
        let mut fixture = Fixture::new();
        let first = fixture.claim("crash-first", 1_000_000);
        let second = fixture.claim("crash-pending", 64 * 1024);
        let root = fixture.materialization_root.clone();
        let repository = fixture.repository.clone();
        let filesystem_id = fixture.filesystem_id.clone();
        {
            let mut owner = fixture.owner().unwrap();
            let first_permit = expect_permit(owner.reserve(&first).unwrap());
            std::fs::create_dir(&root).unwrap();
            std::fs::write(root.join("base"), vec![6_u8; 4_096]).unwrap();
            owner.reconcile_new(first_permit).unwrap();
            let pending = owner.reserve_mutation(&second, &first.claim_id).unwrap();
            assert!(matches!(pending, ManagedStorageAdmission::Materialize(_)));
            std::fs::write(root.join("partial-growth"), vec![7_u8; 2_048]).unwrap();
        }

        drop(fixture.coordinator);
        fixture.coordinator = HostResourceCoordinator::open(&fixture.database).unwrap();
        let mut owner = fixture.owner().unwrap();
        assert!(matches!(
            owner.reserve_mutation(&second, &first.claim_id).unwrap(),
            ManagedStorageAdmission::Existing(claim)
                if claim.state == crate::resources::ManagedStorageClaimState::Reserved
        ));
        let recovered = owner.reconcile_existing(&second).unwrap();
        assert_eq!(
            recovered.state,
            crate::resources::ManagedStorageClaimState::Charged
        );
        let predecessor_lineage = load_managed_storage_lineage(
            &owner.coordinator.conn,
            &repository,
            &filesystem_id,
            &first.claim_id,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            predecessor_lineage.superseded_by_claim_id.as_deref(),
            Some(second.claim_id.as_str())
        );
    }

    #[test]
    fn replacement_root_instance_refuses_mutation_even_when_bytes_match() {
        let mut fixture = Fixture::new();
        let first = fixture.claim("replace-first", 1_000_000);
        let second = fixture.claim("replace-second", 64 * 1024);
        let root = fixture.materialization_root.clone();
        let held_old = fixture._temp.path().join("held-old-root");
        let repository = fixture.repository.clone();
        let filesystem_id = fixture.filesystem_id.clone();
        let mut owner = fixture.owner().unwrap();
        let first_permit = expect_permit(owner.reserve(&first).unwrap());
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("same"), vec![8_u8; 4_096]).unwrap();
        let first_charged = owner.reconcile_new(first_permit).unwrap();
        let first_measured_bytes = first_charged.measured_bytes.unwrap();
        let original_instance_id = load_managed_storage_lineage(
            &owner.coordinator.conn,
            &repository,
            &filesystem_id,
            &first.claim_id,
        )
        .unwrap()
        .unwrap()
        .root_instance_id
        .unwrap();

        std::fs::rename(&root, &held_old).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("same"), vec![8_u8; 4_096]).unwrap();
        let replacement_inventory = scan_complete(&owner.root, &owner.grant, &first).unwrap();
        let replacement_instance_id = replacement_inventory.root_instance_id.unwrap();
        assert_ne!(replacement_instance_id, original_instance_id);
        let error = owner
            .reserve_mutation(&second, &first.claim_id)
            .unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_mutation_baseline_changed")
        );
        assert!(
            owner
                .coordinator
                .managed_storage_claim(&repository, &filesystem_id, &second.claim_id)
                .unwrap()
                .is_none()
        );

        let cleanup = owner
            .coordinator
            .mark_managed_storage_cleanup_pending(&first)
            .unwrap();
        assert_eq!(
            cleanup.state,
            crate::resources::ManagedStorageClaimState::CleanupPending
        );
        std::fs::remove_file(root.join("same")).unwrap();
        std::fs::remove_dir(&root).unwrap();
        let replacement_receipt = VerifiedManagedStorageRemoval::after_complete_no_follow_removal(
            repository.clone(),
            filesystem_id.clone(),
            first.claim_id.clone(),
            first.root_identity.clone(),
            Some(replacement_instance_id),
            "removed-replacement-root".into(),
            0,
            true,
        )
        .unwrap();
        let release_error = owner
            .coordinator
            .release_managed_storage_claim(&replacement_receipt)
            .unwrap_err();
        assert_eq!(
            conflict_code(&release_error),
            Some("managed_storage_root_instance_mismatch")
        );
        let retained = owner
            .coordinator
            .managed_storage_claim(&repository, &filesystem_id, &first.claim_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            retained.state,
            crate::resources::ManagedStorageClaimState::CleanupPending
        );
        assert_eq!(retained.measured_bytes, Some(first_measured_bytes));

        std::fs::remove_file(held_old.join("same")).unwrap();
        std::fs::remove_dir(&held_old).unwrap();
        let original_receipt = VerifiedManagedStorageRemoval::after_complete_no_follow_removal(
            repository.clone(),
            filesystem_id.clone(),
            first.claim_id.clone(),
            first.root_identity.clone(),
            Some(original_instance_id),
            "removed-original-root".into(),
            0,
            true,
        )
        .unwrap();
        assert_eq!(
            owner
                .coordinator
                .release_managed_storage_claim(&original_receipt)
                .unwrap()
                .state,
            crate::resources::ManagedStorageClaimState::Released
        );
    }

    #[test]
    fn managed_storage_retry_after_reopen_is_status_only_for_same_root() {
        let mut fixture = Fixture::new();
        let request = fixture.claim("restart-retry", 4096);
        {
            let mut owner = fixture.owner().unwrap();
            let _permit = expect_permit(owner.reserve(&request).unwrap());
        }

        drop(fixture.coordinator);
        fixture.coordinator = HostResourceCoordinator::open(&fixture.database).unwrap();
        let mut owner = fixture.owner().unwrap();
        match owner.reserve(&request).unwrap() {
            ManagedStorageAdmission::Existing(claim) => {
                assert_eq!(
                    claim.state,
                    crate::resources::ManagedStorageClaimState::Reserved
                );
                assert_eq!(claim.request, request);
            }
            ManagedStorageAdmission::Materialize(_) => {
                panic!("reopened exact claim granted another materialization")
            }
        }
    }

    #[test]
    fn forged_owner_generation_cannot_settle_a_claim_or_grant_a_retry() {
        let mut fixture = Fixture::new();
        let request = fixture.claim("forged-generation", 4096);
        let repository = fixture.repository.clone();
        let filesystem_id = fixture.filesystem_id.clone();
        let mut owner = fixture.owner().unwrap();
        let mut permit = expect_permit(owner.reserve(&request).unwrap());
        permit.generation = permit.generation.saturating_add(1);

        let error = owner.reconcile_new(permit).unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_permit_owner_mismatch")
        );
        let claim = owner
            .coordinator
            .managed_storage_claim(&repository, &filesystem_id, &request.claim_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            claim.state,
            crate::resources::ManagedStorageClaimState::Reserved
        );
        assert!(matches!(
            owner.reserve(&request).unwrap(),
            ManagedStorageAdmission::Existing(existing)
                if existing.state == crate::resources::ManagedStorageClaimState::Reserved
        ));
    }

    #[test]
    fn failed_inventory_stays_reserved_and_uncertain_claims_block_new_ids() {
        let mut fixture = Fixture::new();
        let request = fixture.claim("failed-inventory", 4096);
        let next_request = fixture.claim("new-after-failed-scan", 4096);
        let repository = fixture.repository.clone();
        let filesystem_id = fixture.filesystem_id.clone();
        let root = fixture.materialization_root.clone();
        let external = fixture._temp.path().join("failed-inventory-external");
        let mut owner = fixture.owner().unwrap();
        let permit = expect_permit(owner.reserve(&request).unwrap());

        std::fs::create_dir(&external).unwrap();
        symlink(&external, &root).unwrap();
        assert!(owner.reconcile_new(permit).is_err());
        let reserved = owner
            .coordinator
            .managed_storage_claim(&repository, &filesystem_id, &request.claim_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            reserved.state,
            crate::resources::ManagedStorageClaimState::Reserved
        );
        assert!(matches!(
            owner.reserve(&request).unwrap(),
            ManagedStorageAdmission::Existing(existing)
                if existing.state == crate::resources::ManagedStorageClaimState::Reserved
        ));

        std::fs::remove_file(&root).unwrap();
        let error = owner.reserve(&next_request).unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_materialization_pending")
        );

        let mut uncertain_fixture = Fixture::new();
        let uncertain_request = uncertain_fixture.claim("uncertain-inventory", 4096);
        let blocked_request = uncertain_fixture.claim("blocked-after-uncertain", 4096);
        let mut uncertain_owner = uncertain_fixture.owner().unwrap();
        let permit = expect_permit(uncertain_owner.reserve(&uncertain_request).unwrap());
        let uncertain = uncertain_owner.mark_uncertain(permit).unwrap();
        assert_eq!(
            uncertain.state,
            crate::resources::ManagedStorageClaimState::Uncertain
        );
        assert!(matches!(
            uncertain_owner.reserve(&uncertain_request).unwrap(),
            ManagedStorageAdmission::Existing(existing)
                if existing.state == crate::resources::ManagedStorageClaimState::Uncertain
        ));
        let error = uncertain_owner.reserve(&blocked_request).unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_inventory_uncertain")
        );
    }

    #[test]
    fn managed_storage_inventory_does_not_follow_child_symlinks() {
        let mut fixture = Fixture::new();
        let request = fixture.claim("child-symlink", 4096);
        let root = fixture.materialization_root.clone();
        let external = fixture._temp.path().join("external-child");
        std::fs::create_dir(&external).unwrap();
        std::fs::write(external.join("payload"), vec![7_u8; 8192]).unwrap();
        let mut owner = fixture.owner().unwrap();
        let permit = expect_permit(owner.reserve(&request).unwrap());
        std::fs::create_dir(&root).unwrap();
        symlink(&external, root.join("link-to-external")).unwrap();

        let inventory = scan_complete(&owner.root, &owner.grant, &request).unwrap();
        assert_eq!(inventory.entry_count, 2, "root directory plus symlink only");
        let claim = owner.reconcile_new(permit).unwrap();
        assert_eq!(
            claim.state,
            crate::resources::ManagedStorageClaimState::Charged
        );
        assert_eq!(claim.measured_bytes, Some(inventory.allocated_bytes));
    }

    #[test]
    fn scanner_refuses_entry_depth_and_deadline_limits() {
        let temp = tempfile::tempdir().unwrap();
        let cache_root = temp.path().join("preparation-cache");
        let repository_root = cache_root.join(REPOSITORY);
        std::fs::create_dir_all(&repository_root).unwrap();
        let binding = RootBinding::new(&cache_root, REPOSITORY, MATERIALIZATION).unwrap();
        let materialization_root = repository_root.join(MATERIALIZATION);
        std::fs::create_dir_all(materialization_root.join("nested")).unwrap();
        std::fs::write(materialization_root.join("payload"), b"bounded").unwrap();

        let entry_limits = ScanLimits::new(1, SCAN_MAX_DEPTH, SCAN_MAX_DURATION).unwrap();
        let error = run_inventory_scan(&binding, entry_limits, 2).unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_inventory_incomplete")
        );

        let depth_limits = ScanLimits::new(SCAN_MAX_ENTRIES, 0, SCAN_MAX_DURATION).unwrap();
        let mut depth_scan = InventoryScan::begin(&binding, depth_limits).unwrap();
        let depth_error = loop {
            match depth_scan.poll(1) {
                Ok(InventoryScanPoll::Pending) => {}
                Ok(InventoryScanPoll::Complete(_)) => {
                    panic!("a nested directory exceeded the configured depth")
                }
                Err(error) => break error,
            }
        };
        assert_eq!(
            conflict_code(&depth_error),
            Some("managed_storage_inventory_incomplete")
        );
        let retry_error = depth_scan.poll(8).unwrap_err();
        assert_eq!(
            conflict_code(&retry_error),
            Some("managed_storage_inventory_incomplete")
        );

        let deadline_limits =
            ScanLimits::new(SCAN_MAX_ENTRIES, SCAN_MAX_DEPTH, Duration::from_nanos(1)).unwrap();
        let error = run_inventory_scan(&binding, deadline_limits, 1).unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_inventory_incomplete")
        );
    }

    #[test]
    fn incremental_inventory_poll_budgets_preserve_the_complete_receipt() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.materialization_root.join("nested")).unwrap();
        std::fs::write(fixture.materialization_root.join("z-file"), b"z").unwrap();
        std::fs::write(
            fixture.materialization_root.join("nested").join("a-file"),
            b"nested",
        )
        .unwrap();
        let binding =
            RootBinding::new(&fixture.preparation_cache_root, REPOSITORY, MATERIALIZATION).unwrap();
        let limits = ScanLimits::existing_owner();
        let mut zero_budget_scan = InventoryScan::begin(&binding, limits).unwrap();
        let zero_budget_error = zero_budget_scan.poll(0).unwrap_err();
        assert_eq!(
            conflict_code(&zero_budget_error),
            Some("managed_storage_inventory_incomplete")
        );

        let one_entry_at_a_time = run_inventory_scan(&binding, limits, 1).unwrap();
        let larger_polls = run_inventory_scan(&binding, limits, 32).unwrap();
        let expected = expected_fixed_tree_inventory(&binding);

        for actual in [&one_entry_at_a_time, &larger_polls] {
            assert_eq!(actual.allocated_bytes(), expected.0);
            assert_eq!(actual.root_instance_id(), expected.1.as_deref());
            assert_eq!(actual.entry_count(), expected.2);
            assert_eq!(actual.inventory_digest(), expected.3.as_str());
            assert_eq!(actual.root_present(), expected.4);
        }
    }

    #[test]
    fn managed_storage_root_set_one_root_matches_independent_inventory_oracle() {
        let mut fixture = Fixture::new();
        std::fs::create_dir_all(fixture.materialization_root.join("nested")).unwrap();
        std::fs::write(fixture.materialization_root.join("z-file"), b"z").unwrap();
        std::fs::write(
            fixture.materialization_root.join("nested").join("a-file"),
            b"nested",
        )
        .unwrap();
        let binding = capture_root_set(&fixture, &[MATERIALIZATION]);
        let single_root =
            RootBinding::new(&fixture.preparation_cache_root, REPOSITORY, MATERIALIZATION).unwrap();
        let expected = expected_fixed_tree_inventory(&single_root);
        let mut owner = fixture.root_set_owner(&binding).unwrap();
        let lease_id = owner.grant.lease.lease_id.clone();
        let generation = owner.grant.lease.generation;

        let receipt = scan_root_set(&mut owner, &binding, 1).unwrap();

        assert_eq!(receipt.repository(), REPOSITORY);
        assert_eq!(receipt.root_set_digest(), binding.root_set_digest());
        assert_eq!(receipt.lease_id(), lease_id);
        assert_eq!(receipt.generation(), generation);
        assert_eq!(receipt.roots().len(), 1);
        let root = &receipt.roots()[0];
        assert_eq!(root.materialization(), MATERIALIZATION);
        assert_eq!(root.filesystem_id(), single_root.filesystem_id());
        assert_eq!(root.root_identity(), single_root.root_identity());
        assert_eq!(root.root_instance_id(), expected.1.as_deref().unwrap());
        assert_eq!(root.allocated_bytes(), expected.0);
        assert_eq!(root.entry_count(), expected.2);
        assert_eq!(root.inventory_digest(), expected.3);
        assert_eq!(receipt.allocated_bytes(), expected.0);
        assert_eq!(receipt.entry_count(), expected.2);
        assert_eq!(receipt.inventory_digest().len(), 64);
        owner.finish().unwrap();
    }

    #[test]
    fn managed_storage_root_set_is_sorted_finite_and_refuses_duplicates() {
        let mut fixture = Fixture::new();
        let second_materialization = "cccccccccccc";
        std::fs::create_dir_all(&fixture.materialization_root).unwrap();
        std::fs::create_dir_all(fixture.repository_root.join(second_materialization)).unwrap();
        let first_order = capture_root_set(&fixture, &[MATERIALIZATION, second_materialization]);
        let reverse_order = capture_root_set(&fixture, &[second_materialization, MATERIALIZATION]);

        assert_eq!(first_order.root_count(), 2);
        assert_eq!(
            first_order.root_set_digest(),
            reverse_order.root_set_digest()
        );
        assert!(
            first_order
                .roots
                .windows(2)
                .all(|pair| pair[0].root_identity() < pair[1].root_identity())
        );

        let mut owner = fixture.root_set_owner(&first_order).unwrap();
        let receipt = scan_root_set(&mut owner, &first_order, 1).unwrap();
        assert_eq!(receipt.roots().len(), 2);
        for (actual, expected) in receipt.roots().iter().zip(&first_order.roots) {
            assert_eq!(actual.materialization(), expected.materialization());
            assert_eq!(actual.root_identity(), expected.root_identity());
        }
        assert_eq!(
            receipt.allocated_bytes(),
            receipt
                .roots()
                .iter()
                .map(ManagedStorageRootInventoryReceipt::allocated_bytes)
                .sum::<u64>()
        );
        assert_eq!(
            receipt.entry_count(),
            receipt
                .roots()
                .iter()
                .map(ManagedStorageRootInventoryReceipt::entry_count)
                .sum::<usize>()
        );
        assert_eq!(receipt.inventory_digest().len(), 64);
        owner.finish().unwrap();

        let duplicate = vec![MATERIALIZATION.to_owned(), MATERIALIZATION.to_owned()];
        let error = ManagedStorageRootSetBinding::capture(
            &fixture.preparation_cache_root,
            REPOSITORY,
            &duplicate,
        )
        .unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_root_set_overlap")
        );

        let too_many = vec![second_materialization.to_owned(); ROOT_SET_MAX_ROOTS + 1];
        let error = ManagedStorageRootSetBinding::capture(
            &fixture.preparation_cache_root,
            REPOSITORY,
            &too_many,
        )
        .unwrap_err();
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_root_set_invalid")
        );
    }

    #[test]
    fn managed_storage_root_set_refuses_duplicate_directory_instances() {
        let receipt = ManagedStorageRootInventoryReceipt {
            materialization: MATERIALIZATION.into(),
            filesystem_id: "unix-device-v1:1".into(),
            root_identity: "path-v1:first".into(),
            root_instance_id: "unix-inode-v1:1:2".into(),
            allocated_bytes: 0,
            entry_count: 1,
            inventory_digest: "first".into(),
        };

        let error = validate_unique_root_instance(&[receipt], "unix-inode-v1:1:2").unwrap_err();

        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_root_set_overlap")
        );
    }

    #[test]
    fn managed_storage_root_set_scan_refuses_root_replacement_and_cannot_resume() {
        let mut fixture = Fixture::new();
        std::fs::create_dir_all(&fixture.materialization_root).unwrap();
        for index in 0..8 {
            std::fs::write(
                fixture.materialization_root.join(format!("entry-{index}")),
                [index as u8; 8],
            )
            .unwrap();
        }
        let binding = capture_root_set(&fixture, &[MATERIALIZATION]);
        let repository_root = fixture.repository_root.clone();
        let materialization_root = fixture.materialization_root.clone();
        let mut owner = fixture.root_set_owner(&binding).unwrap();
        let mut scan = owner.begin_root_set_inventory_scan(&binding).unwrap();
        assert!(matches!(
            owner.poll_root_set_inventory_scan(&mut scan, 1).unwrap(),
            ManagedStorageRootSetInventoryPoll::Pending
        ));

        let moved = repository_root.join("bbbbbbbbbbbb-moved");
        std::fs::rename(&materialization_root, &moved).unwrap();
        std::fs::create_dir(&materialization_root).unwrap();
        std::fs::write(materialization_root.join("replacement"), b"new").unwrap();

        let error = loop {
            match owner.poll_root_set_inventory_scan(&mut scan, 1) {
                Ok(ManagedStorageRootSetInventoryPoll::Pending) => {}
                Ok(ManagedStorageRootSetInventoryPoll::Complete(_)) => {
                    panic!("a replaced root name must not produce a complete receipt")
                }
                Err(error) => break error,
            }
        };
        assert_eq!(
            conflict_code(&error),
            Some("managed_storage_inventory_incomplete")
        );
        let retry_error = owner
            .poll_root_set_inventory_scan(&mut scan, 1)
            .unwrap_err();
        assert_eq!(
            conflict_code(&retry_error),
            Some("managed_storage_inventory_incomplete")
        );
    }

    #[test]
    fn managed_storage_root_set_polls_renew_the_exact_owner_lease() {
        let mut fixture = Fixture::new();
        std::fs::create_dir_all(&fixture.materialization_root).unwrap();
        for index in 0..16 {
            std::fs::write(
                fixture.materialization_root.join(format!("entry-{index}")),
                [index as u8; 16],
            )
            .unwrap();
        }
        let binding = capture_root_set(&fixture, &[MATERIALIZATION]);
        let mut owner = fixture.root_set_owner(&binding).unwrap();
        let mut scan = owner.begin_root_set_inventory_scan(&binding).unwrap();
        let initial_expiry = owner.grant.lease.expires_at;
        std::thread::sleep(Duration::from_millis(3));

        assert!(matches!(
            owner.poll_root_set_inventory_scan(&mut scan, 1).unwrap(),
            ManagedStorageRootSetInventoryPoll::Pending
        ));
        assert!(owner.grant.lease.expires_at > initial_expiry);

        loop {
            match owner.poll_root_set_inventory_scan(&mut scan, 32).unwrap() {
                ManagedStorageRootSetInventoryPoll::Pending => {}
                ManagedStorageRootSetInventoryPoll::Complete(receipt) => {
                    assert_eq!(receipt.lease_id(), owner.grant.lease.lease_id);
                    assert_eq!(receipt.generation(), owner.grant.lease.generation);
                    break;
                }
            }
        }
        owner.finish().unwrap();
    }

    #[test]
    fn managed_storage_root_set_refuses_a_stale_owner_grant() {
        let mut fixture = Fixture::new();
        std::fs::create_dir_all(&fixture.materialization_root).unwrap();
        let binding = capture_root_set(&fixture, &[MATERIALIZATION]);
        let grant = fixture.coordinator.acquire(&fixture.lease_request).unwrap();
        let stale_grant = grant.clone();
        let database = fixture.database.clone();
        let mut second_coordinator = HostResourceCoordinator::open(&database).unwrap();
        second_coordinator
            .release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
            .unwrap();

        let result = fixture.coordinator.begin_managed_storage_root_set_owner(
            stale_grant,
            REPOSITORY,
            &fixture.preparation_cache_root,
            &binding,
            60,
        );
        let error = match result {
            Ok(_) => panic!("a released grant must not start a root-set owner"),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            HostResourceError::RequestNotActive { state, .. } if state == "released"
        ));
    }

    #[test]
    fn scanner_rejects_directory_and_regular_file_replacement_between_stat_and_open() {
        let temp = tempfile::tempdir().unwrap();
        let parent_path = std::fs::canonicalize(temp.path()).unwrap();
        let parent_fd = open_absolute_directory_nofollow(&parent_path).unwrap();
        let directory_path = parent_path.join("directory");
        std::fs::create_dir(&directory_path).unwrap();
        let directory_name = CString::new("directory").unwrap();
        let expected_directory = stat_at(
            parent_fd.as_raw_fd(),
            &directory_name,
            libc::AT_SYMLINK_NOFOLLOW,
        )
        .unwrap();
        let renamed_directory = parent_path.join("renamed-directory");
        std::fs::rename(&directory_path, &renamed_directory).unwrap();
        std::fs::create_dir(&directory_path).unwrap();
        let replacement_directory =
            openat_directory(parent_fd.as_raw_fd(), &directory_name, &directory_path).unwrap();
        let opened_directory = fstat(replacement_directory.as_raw_fd(), &directory_path).unwrap();
        assert!(
            ensure_same_identity(
                &expected_directory,
                &opened_directory,
                "directory replacement"
            )
            .is_err()
        );

        let file_path = parent_path.join("regular");
        std::fs::write(&file_path, b"same bytes").unwrap();
        let file_name = CString::new("regular").unwrap();
        let expected_file =
            stat_at(parent_fd.as_raw_fd(), &file_name, libc::AT_SYMLINK_NOFOLLOW).unwrap();
        let renamed_file = parent_path.join("renamed-regular");
        std::fs::rename(&file_path, &renamed_file).unwrap();
        std::fs::write(&file_path, b"same bytes").unwrap();
        let replacement_file =
            openat_regular(parent_fd.as_raw_fd(), &file_name, &file_path).unwrap();
        let opened_file = fstat(replacement_file.as_raw_fd(), &file_path).unwrap();
        assert!(ensure_same_identity(&expected_file, &opened_file, "file replacement").is_err());
    }
}
