//! Creating the fresh store and naming the next step.

use super::*;

pub(super) fn create_fresh_store_with_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<DirectoryIdentity> {
    validate_root()?;
    retained.debt.validate()?;
    let root = open_cache_root(cache_root)?;
    verify_retained_sidecar(&root, retained)?;
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::CreateFreshStore {
        return Err(invalid_record(
            "rotation is not ready for a fresh cache store",
        ));
    }
    let proof = read_fresh_stage_proof(&root, &retained.debt.repository)?
        .ok_or_else(|| invalid_record("fresh replacement has no durable stage proof"))?;
    validate_fresh_stage_state(&root, &proof)?;
    let stage_name = RotationDebt::fresh_stage_component(&retained.debt.repository)?;
    let current_name = component(&retained.debt.repository)?;
    let retired_name = component(retained.debt.retired_component())?;
    if entry_exists(root.as_raw_fd(), &current_name)?
        || entry_exists(root.as_raw_fd(), &retired_name)?
    {
        return Err(invalid_record(
            "fresh replacement paths changed before installation",
        ));
    }
    let stage = open_directory_at(root.as_raw_fd(), &stage_name)?;
    let stage_identity = identity_for_directory(&stage)?;
    if !stage_identity.same_directory(&proof.fresh_store)
        || !stage_identity.same_filesystem(&retained.debt.cache_root)
        || !directory_is_empty(&stage)?
    {
        return Err(invalid_record(
            "staged replacement changed before installation",
        ));
    }
    validate_fresh_stage_state(&root, &proof)?;
    validate_root()?;
    rename_noreplace(
        root.as_raw_fd(),
        &stage_name,
        root.as_raw_fd(),
        &current_name,
    )?;
    root.sync_all()?;

    let fresh = open_directory_at(root.as_raw_fd(), &current_name)?;
    let identity = identity_for_directory(&fresh)?;
    if !identity.same_directory(&proof.fresh_store)
        || !identity.same_filesystem(&retained.debt.cache_root)
        || !directory_is_empty(&fresh)?
        || entry_exists(root.as_raw_fd(), &stage_name)?
    {
        return Err(invalid_record(
            "installed cache store does not match its staged identity",
        ));
    }
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::ClearCompletedDebt {
        return Err(invalid_record(
            "fresh cache store changed before debt clearing",
        ));
    }
    Ok(identity)
}

pub(super) fn recovery_step_at(root: &File, debt: &RotationDebt) -> io::Result<RecoveryStep> {
    debt.validate()?;
    let root_identity = identity_for_directory(root)?;
    if !root_identity.same_directory(&debt.cache_root) {
        return Err(invalid_record(
            "cache root changed during rotation recovery",
        ));
    }
    let current_name = component(&debt.repository)?;
    let retired_name = component(&debt.retired_component)?;
    let current = directory_identity_at(root.as_raw_fd(), &current_name)?;
    let retired = directory_identity_at(root.as_raw_fd(), &retired_name)?;
    if let Some(proof) = read_fresh_stage_proof(root, &debt.repository)? {
        validate_fresh_stage_state(root, &proof)?;
        if current
            .as_ref()
            .is_some_and(|identity| identity.same_directory(&proof.fresh_store))
            && retired.is_none()
        {
            return Ok(RecoveryStep::ClearCompletedDebt);
        }
        if current.is_none()
            && retired.is_none()
            && directory_identity_at(
                root.as_raw_fd(),
                &RotationDebt::fresh_stage_component(&debt.repository)?,
            )?
            .is_some()
        {
            return Ok(RecoveryStep::CreateFreshStore);
        }
    }
    let fresh_empty = match (&current, &retired) {
        (Some(identity), None)
            if !identity.same_directory(&debt.original_store)
                && identity.same_filesystem(&debt.cache_root) =>
        {
            directory_is_empty_at(root.as_raw_fd(), &current_name)?
        }
        _ => false,
    };
    Ok(classify_recovery(
        debt,
        current.as_ref(),
        retired.as_ref(),
        fresh_empty,
    ))
}
