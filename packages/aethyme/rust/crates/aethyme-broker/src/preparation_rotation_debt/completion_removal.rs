//! Removing the record of completed debt.

use super::*;

pub(super) fn clear_completed_with_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    clear_completed_with_sync_and_root_guard(cache_root, retained, File::sync_all, validate_root)
}

pub(super) fn clear_completed_with_sync_and_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    sync_root: impl FnOnce(&File) -> io::Result<()>,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    validate_root()?;
    retained.debt.validate()?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&retained.debt.cache_root) {
        return Err(invalid_record("cache root changed before debt removal"));
    }
    let name = RotationDebt::record_component(&retained.debt.repository)?;
    let scratch_name = RotationDebt::scratch_component(&retained.debt.repository)?;
    if read_component(root.as_raw_fd(), &scratch_name)?.is_some() {
        return Err(invalid_record(
            "unpublished scratch prevents clearing completed rotation debt",
        ));
    }
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::ClearCompletedDebt {
        return Err(invalid_record("rotation debt is not in a clearable state"));
    }
    let current = read_component(root.as_raw_fd(), &name)?
        .ok_or_else(|| invalid_record("rotation witness disappeared before removal"))?;
    if current.identity != retained.marker || current.bytes != encode(&retained.debt)? {
        return Err(invalid_record("rotation witness changed before removal"));
    }
    if read_component(root.as_raw_fd(), &scratch_name)?.is_some()
        || recovery_step_at(&root, &retained.debt)? != RecoveryStep::ClearCompletedDebt
    {
        return Err(invalid_record(
            "rotation state changed before completed witness removal",
        ));
    }
    let final_witness = read_component(root.as_raw_fd(), &name)?
        .ok_or_else(|| invalid_record("rotation witness disappeared before removal"))?;
    if final_witness.identity != retained.marker || final_witness.bytes != encode(&retained.debt)? {
        return Err(invalid_record("rotation witness changed before removal"));
    }
    ensure_component_identity(root.as_raw_fd(), &name, retained.marker)?;
    validate_root()?;
    unlink_component(root.as_raw_fd(), &name)?;
    sync_root(&root)
}
