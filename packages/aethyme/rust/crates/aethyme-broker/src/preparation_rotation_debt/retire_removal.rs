//! Retiring the original store and preparing its removal.

use super::*;

pub(super) fn retire_original_store_with_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    validate_root()?;
    if recovery_step(cache_root, &retained.debt)? != RecoveryStep::RenameOriginalStore {
        return Err(invalid_record("original cache is not ready to be retired"));
    }
    let witness = prepare_tree_witness(cache_root, retained, validate_root)?;
    let root = open_cache_root(cache_root)?;
    verify_retained_sidecar(&root, retained)?;
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::RenameOriginalStore {
        return Err(invalid_record("original cache is not ready to be retired"));
    }

    let current_name = component(&retained.debt.repository)?;
    let retired_name = component(&retained.debt.retired_component)?;
    let current_directory = open_directory_at(root.as_raw_fd(), &current_name)?;
    let current_identity = identity_for_directory(&current_directory)?;
    if !current_identity.same_directory(&retained.debt.original_store)
        || !current_identity.same_filesystem(&retained.debt.cache_root)
    {
        return Err(invalid_record(
            "original cache identity changed before retirement",
        ));
    }
    verify_tree_witness(&current_directory, retained, &witness)?;
    let named_identity = directory_identity_at(root.as_raw_fd(), &current_name)?
        .ok_or_else(|| invalid_record("original cache disappeared before retirement"))?;
    if !named_identity.same_directory(&current_identity) {
        return Err(invalid_record(
            "original cache name changed before retirement",
        ));
    }
    if entry_exists(root.as_raw_fd(), &retired_name)? {
        return Err(invalid_record("retired cache path already exists"));
    }
    verify_retained_sidecar(&root, retained)?;
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::RenameOriginalStore {
        return Err(invalid_record(
            "rotation state changed before cache retirement",
        ));
    }
    let final_source = directory_identity_at(root.as_raw_fd(), &current_name)?
        .ok_or_else(|| invalid_record("original cache disappeared before retirement"))?;
    if !final_source.same_directory(&current_identity) {
        return Err(invalid_record(
            "original cache name changed before retirement",
        ));
    }
    verify_tree_witness(&current_directory, retained, &witness)?;
    validate_root()?;
    rename_noreplace(
        root.as_raw_fd(),
        &current_name,
        root.as_raw_fd(),
        &retired_name,
    )?;
    root.sync_all()?;

    let moved = open_directory_at(root.as_raw_fd(), &retired_name)?;
    let moved_identity = identity_for_directory(&moved)?;
    if !moved_identity.same_directory(&retained.debt.original_store)
        || !moved_identity.same_filesystem(&retained.debt.cache_root)
    {
        return Err(invalid_record(
            "retired cache identity changed after rename",
        ));
    }
    verify_tree_witness(&moved, retained, &witness)
}

pub(super) fn prepare_retired_store_removal_with_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<RetiredTreeWitness> {
    validate_root()?;
    if recovery_step(cache_root, &retained.debt)? != RecoveryStep::RemoveRetiredStore {
        return Err(invalid_record(
            "no retired cache store is ready for removal",
        ));
    }
    prepare_tree_witness(cache_root, retained, validate_root)
}
