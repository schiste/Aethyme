//! Removing an authorized orphan tree in passes.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn remove_orphan_residue_pass(
    root: &PinnedOrphanRoot,
    entries: &std::collections::BTreeMap<String, OrphanResidueEntry>,
    proof: &crate::events::FinishCleanupRecoveryProof,
    budget: &mut OrphanResidueBudget,
) -> Result<OrphanRemovePass, String> {
    budget.begin_removal_pass();
    root.ensure_binding()?;
    let outcome = remove_orphan_directory_contents(
        root,
        &root.root,
        "",
        &mut Vec::new(),
        entries,
        proof,
        budget,
    )?;
    if outcome == OrphanRemovePass::Retry {
        return Ok(outcome);
    }
    root.remove_empty()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn remove_authorized_orphan_tree(
    repository: &crate::git::GitRepo,
    root_path: &Path,
    proof: &crate::events::FinishCleanupRecoveryProof,
) -> Result<(), String> {
    validate_disposable_prefixes(&proof.disposable_ignored_root_prefixes)?;
    let deadline = std::time::Instant::now() + ORPHAN_RESIDUE_SCAN_BUDGET;
    let mut budget = OrphanResidueBudget::new(deadline);
    let Some(root) = PinnedOrphanRoot::open(root_path, proof)? else {
        return Ok(());
    };
    for attempt in 1..=3 {
        if std::time::Instant::now() >= deadline {
            return Err(
                "orphan residue processing exceeded its time budget; preserved the remainder"
                    .into(),
            );
        }
        root.ensure_binding()?;
        let tracked = repository
            .tracked_tree_files_at(&proof.head, deadline)
            .map_err(|error| format!("cannot inspect the pinned tracked tree: {error}"))?;
        if tracked.iter().any(|entry| entry.mode == "160000") {
            return Err("the pinned checkout contains a submodule; preserved orphan residue for manual inspection".into());
        }
        let tracked_files = tracked
            .into_iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut entries = std::collections::BTreeMap::new();
        budget.begin_inventory();
        collect_orphan_residue(
            &root,
            &root.root,
            "",
            proof,
            &tracked_files,
            &mut budget,
            &mut entries,
        )?;
        match remove_orphan_residue_pass(&root, &entries, proof, &mut budget)? {
            OrphanRemovePass::Complete => return Ok(()),
            OrphanRemovePass::Retry if attempt < 3 => {}
            OrphanRemovePass::Retry => break,
        }
    }
    Err("new residue kept the orphan directory non-empty after three bounded passes".into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn remove_authorized_orphan_tree(
    _repository: &crate::git::GitRepo,
    _root: &Path,
    _proof: &crate::events::FinishCleanupRecoveryProof,
) -> Result<(), String> {
    Err("safe orphan residue removal is unavailable on this platform".into())
}
