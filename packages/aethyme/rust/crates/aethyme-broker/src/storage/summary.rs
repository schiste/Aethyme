//! Summing a plan.

use super::*;

pub(super) fn summarise(
    roots: &[StorageRoot],
    candidates: &[StorageCandidate],
    primary_checkouts: &[StoragePrimaryCheckout],
    primary_candidates: &[StoragePrimaryCandidate],
    preparation_entries: &[StoragePreparationEntry],
    preparation_candidates: &[StoragePreparationCandidate],
) -> StorageSummary {
    let owner_present_count = roots
        .iter()
        .filter(|root| root.owner_exists == Some(true))
        .count();
    let owner_missing_count = roots
        .iter()
        .filter(|root| root.owner_exists == Some(false))
        .count();
    let on_disk_directory_count = roots.iter().map(|root| root.on_disk_directory_count).sum();
    let estimated_bytes = sized_sum(roots.iter().map(|root| root.estimated_bytes));
    let estimated_inodes = sized_sum(roots.iter().map(|root| root.estimated_inodes));
    let reclaimable_bytes = sized_sum(candidates.iter().map(|candidate| candidate.estimated_bytes));
    let reclaimable_inodes = sized_sum(
        candidates
            .iter()
            .map(|candidate| candidate.estimated_inodes),
    );
    let primary_reclaimable_bytes = sized_sum(
        primary_candidates
            .iter()
            .map(|candidate| candidate.estimated_bytes),
    );
    let primary_reclaimable_inodes = sized_sum(
        primary_candidates
            .iter()
            .map(|candidate| candidate.estimated_inodes),
    );
    StorageSummary {
        root_count: roots.len(),
        on_disk_directory_count,
        owner_present_count,
        owner_missing_count,
        orphan_root_count: candidates
            .iter()
            .filter(|candidate| candidate.kind == StorageCandidateKind::OrphanRoot)
            .count(),
        stray_directory_count: candidates
            .iter()
            .filter(|candidate| candidate.kind == StorageCandidateKind::StrayDirectory)
            .count(),
        empty_root_count: candidates
            .iter()
            .filter(|candidate| candidate.kind == StorageCandidateKind::EmptyRoot)
            .count(),
        candidate_count: candidates.len(),
        primary_checkout_count: primary_checkouts.len(),
        primary_artifact_count: primary_checkouts
            .iter()
            .map(|checkout| checkout.artifacts.len())
            .sum(),
        primary_candidate_count: primary_candidates.len(),
        preparation_entry_count: preparation_entries.len(),
        preparation_candidate_count: preparation_candidates.len(),
        preparation_reclaimable_bytes: sized_sum(
            preparation_candidates
                .iter()
                .map(|candidate| candidate.estimated_bytes),
        ),
        preparation_reclaimable_inodes: sized_sum(
            preparation_candidates
                .iter()
                .map(|candidate| candidate.estimated_inodes),
        ),
        broker_branch_ref_count: roots
            .iter()
            .flat_map(|root| &root.session_branches)
            .filter(|branch| branch.ownership == StorageBranchOwnership::SessionLedger)
            .count(),
        unclaimed_agent_branch_ref_count: roots
            .iter()
            .flat_map(|root| &root.session_branches)
            .filter(|branch| branch.ownership == StorageBranchOwnership::Unknown)
            .count(),
        incomplete_branch_inventory_root_count: roots
            .iter()
            .filter(|root| {
                root.marker_status == StorageMarkerStatus::Valid
                    && root.owner_exists == Some(true)
                    && !root.session_branch_inventory_complete
            })
            .count(),
        estimated_bytes,
        estimated_inodes,
        reclaimable_bytes,
        reclaimable_inodes,
        primary_reclaimable_bytes,
        primary_reclaimable_inodes,
        sized: roots.iter().all(|root| root.sized),
    }
}

pub(super) fn sized_sum(values: impl Iterator<Item = Option<u64>>) -> Option<u64> {
    let mut total = 0_u64;
    for value in values {
        total = total.saturating_add(value?);
    }
    Some(total)
}
