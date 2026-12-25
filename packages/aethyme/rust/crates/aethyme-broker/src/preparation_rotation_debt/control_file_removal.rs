//! Removing control files.

use super::*;

pub(super) fn remove_control_file(root: &File, name: &CStr, expected: &[u8]) -> io::Result<()> {
    let current = read_component(root.as_raw_fd(), name)?
        .ok_or_else(|| invalid_record("fresh-stage control record disappeared"))?;
    if current.bytes != expected {
        return Err(invalid_record("fresh-stage control record changed"));
    }
    ensure_component_identity(root.as_raw_fd(), name, current.identity)?;
    unlink_component(root.as_raw_fd(), name)?;
    root.sync_all()
}

pub(super) fn clear_fresh_stage_proof_with_root_guard(
    cache_root: &Path,
    proof: &FreshStageProof,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    validate_root()?;
    proof.validate(&proof.debt)?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&proof.debt.cache_root) {
        return Err(invalid_record(
            "cache root changed before stage-proof removal",
        ));
    }
    validate_fresh_stage_state(&root, proof)?;
    let stage_name = RotationDebt::fresh_stage_component(&proof.debt.repository)?;
    let intent_name = RotationDebt::fresh_stage_intent_component(&proof.debt.repository)?;
    let intent_scratch_name =
        RotationDebt::fresh_stage_intent_scratch_component(&proof.debt.repository)?;
    let proof_name = RotationDebt::fresh_stage_proof_component(&proof.debt.repository)?;
    let proof_scratch_name =
        RotationDebt::fresh_stage_proof_scratch_component(&proof.debt.repository)?;
    let current_name = component(&proof.debt.repository)?;
    let retired_name = component(proof.debt.retired_component())?;
    if entry_exists(root.as_raw_fd(), &stage_name)?
        || entry_exists(root.as_raw_fd(), &retired_name)?
        || entry_exists(root.as_raw_fd(), &intent_name)?
        || entry_exists(root.as_raw_fd(), &intent_scratch_name)?
        || entry_exists(root.as_raw_fd(), &proof_scratch_name)?
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::record_component(&proof.debt.repository)?,
        )?
        .is_some()
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::scratch_component(&proof.debt.repository)?,
        )?
        .is_some()
    {
        return Err(invalid_record(
            "fresh-store proof is not ready for final removal",
        ));
    }
    let current = open_directory_at(root.as_raw_fd(), &current_name)?;
    let current_identity = identity_for_directory(&current)?;
    if !current_identity.same_directory(&proof.fresh_store) || !directory_is_empty(&current)? {
        return Err(invalid_record(
            "installed fresh cache changed before proof removal",
        ));
    }
    let proof_bytes = proof.encode()?;
    let existing = read_component(root.as_raw_fd(), &proof_name)?
        .ok_or_else(|| invalid_record("fresh-store proof disappeared before removal"))?;
    if existing.bytes != proof_bytes {
        return Err(invalid_record("fresh-store proof changed before removal"));
    }
    ensure_component_identity(root.as_raw_fd(), &proof_name, existing.identity)?;
    validate_root()?;
    unlink_component(root.as_raw_fd(), &proof_name)?;
    root.sync_all()
}
