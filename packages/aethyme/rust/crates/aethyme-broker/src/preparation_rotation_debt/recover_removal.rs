//! The recovery of one debt, which removes its retired store.

use super::*;

pub(super) fn recover_inner_with_root_guard(
    cache_root: &Path,
    repository: &str,
    deadline: Instant,
    retain_fresh_proof_for_journal: bool,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> Result<RecoveryProgress, RecoveryError> {
    let mut progress = RecoveryProgress::default();
    if !is_hex(repository, 64, 64) {
        return Err(recovery_error(
            progress,
            invalid_record("repository identity is malformed"),
        ));
    }
    if Instant::now() >= deadline {
        return Err(recovery_error(progress, deadline_error()));
    }

    validate_root().map_err(|source| recovery_error(progress, source))?;
    let retained =
        match read_or_promote_scratch_with_root_guard(cache_root, repository, validate_root) {
            Ok(Some(retained)) => retained,
            Ok(None) => {
                match std::fs::symlink_metadata(cache_root) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        progress.complete = true;
                        return Ok(progress);
                    }
                    Err(error) => return Err(recovery_error(progress, error)),
                    Ok(_) => {}
                }
                if let Some(debt) = stage_transaction_debt(cache_root, repository)
                    .map_err(|source| recovery_error(progress, source))?
                {
                    let root = open_cache_root(cache_root)
                        .map_err(|source| recovery_error(progress, source))?;
                    let proof = read_fresh_stage_proof(&root, repository)
                        .map_err(|source| recovery_error(progress, source))?;
                    if let Some(proof) = proof {
                        validate_fresh_stage_state(&root, &proof)
                            .map_err(|source| recovery_error(progress, source))?;
                        let step = recovery_step_at(&root, &debt)
                            .map_err(|source| recovery_error(progress, source))?;
                        if step == RecoveryStep::ClearCompletedDebt {
                            progress.found_debt = true;
                            progress.complete = true;
                            if !retain_fresh_proof_for_journal {
                                clear_fresh_stage_proof_with_root_guard(
                                    cache_root,
                                    &proof,
                                    validate_root,
                                )
                                .map_err(|source| recovery_error(progress, source))?;
                            }
                            return Ok(progress);
                        }
                    }
                    ensure_fresh_stage_with_root_guard(cache_root, &debt, true, validate_root)
                        .map_err(|source| recovery_error(progress, source))?;
                    restore_from_journal_with_root_guard(cache_root, &debt, validate_root)
                        .map_err(|source| recovery_error(progress, source))?
                } else {
                    if has_fixed_retired_store(cache_root, repository)
                        .map_err(|source| recovery_error(progress, source))?
                    {
                        return Err(recovery_error(
                            progress,
                            invalid_record("fixed retired cache has no valid rotation witness"),
                        ));
                    }
                    progress.complete = true;
                    return Ok(progress);
                }
            }
            Err(source) => return Err(recovery_error(progress, source)),
        };
    progress.found_debt = true;
    let fresh_proof =
        ensure_fresh_stage_with_root_guard(cache_root, &retained.debt, true, validate_root)
            .map_err(|source| recovery_error(progress, source))?;

    // A valid transition takes at most four steps. The larger hard bound also
    // makes unexpected state oscillation fail closed without an unbounded
    // loop while the caller holds a host resource lease.
    for _ in 0..8 {
        if Instant::now() >= deadline {
            return Err(recovery_error(progress, deadline_error()));
        }
        let step = recovery_step(cache_root, &retained.debt)
            .map_err(|source| recovery_error(progress, source))?;
        match step {
            RecoveryStep::RenameOriginalStore => {
                retire_original_store_with_root_guard(cache_root, &retained, validate_root)
                    .map_err(|source| recovery_error(progress, source))?
            }
            RecoveryStep::RemoveRetiredStore => {
                let witness = prepare_retired_store_removal_with_root_guard(
                    cache_root,
                    &retained,
                    validate_root,
                )
                .map_err(|source| recovery_error(progress, source))?;
                let retired_path = cache_root.join(retained.debt.retired_component());
                let pinned = crate::gc::PinnedTreeRemoval::open(&retired_path)
                    .map_err(|source| recovery_error(progress, source))?;
                let identity = pinned
                    .object_identity()
                    .map_err(|source| recovery_error(progress, source))?;
                let filesystem_identity = pinned
                    .filesystem_identity()
                    .map_err(|source| recovery_error(progress, source))?;
                let matches = witness
                    .matches_pinned_identity(identity.device, identity.inode, &filesystem_identity)
                    .map_err(|source| recovery_error(progress, source))?;
                if !matches {
                    return Err(recovery_error(
                        progress,
                        invalid_record("pinned retired cache does not match its debt witness"),
                    ));
                }
                let witness_name = witness
                    .component()
                    .map_err(|source| recovery_error(progress, source))?
                    .to_owned();
                validate_root().map_err(|source| recovery_error(progress, source))?;
                let root_guard = std::cell::RefCell::new(&mut *validate_root);
                match pinned.remove_verified_witness_with_progress_and_guard_refusing_special_nodes(
                    &witness_name,
                    Some(deadline),
                    |bytes| {
                        let mut validate = root_guard.borrow_mut();
                        validate()?;
                        witness.validate_bytes(bytes)
                    },
                    || {
                        let mut validate = root_guard.borrow_mut();
                        validate()
                    },
                ) {
                    Ok((crate::gc::TreeRemoval::Complete, entries)) => {
                        progress.entries_reclaimed =
                            progress.entries_reclaimed.saturating_add(entries);
                    }
                    Ok((crate::gc::TreeRemoval::Interrupted, entries)) => {
                        progress.entries_reclaimed =
                            progress.entries_reclaimed.saturating_add(entries);
                        return Err(recovery_error(progress, deadline_error()));
                    }
                    Err(error) => {
                        progress.entries_reclaimed = progress
                            .entries_reclaimed
                            .saturating_add(error.entries_reclaimed);
                        return Err(recovery_error(progress, error.source));
                    }
                }
            }
            RecoveryStep::CreateFreshStore => {
                create_fresh_store_with_root_guard(cache_root, &retained, validate_root)
                    .map_err(|source| recovery_error(progress, source))?;
            }
            RecoveryStep::ClearCompletedDebt => {
                clear_completed_with_root_guard(cache_root, &retained, validate_root)
                    .map_err(|source| recovery_error(progress, source))?;
                progress.complete = true;
                if !retain_fresh_proof_for_journal {
                    clear_fresh_stage_proof_with_root_guard(
                        cache_root,
                        &fresh_proof,
                        validate_root,
                    )
                    .map_err(|source| recovery_error(progress, source))?;
                }
                return Ok(progress);
            }
            RecoveryStep::Conflict => {
                return Err(recovery_error(
                    progress,
                    invalid_record("rotation debt conflicts with current cache state"),
                ));
            }
        }
    }
    Err(recovery_error(
        progress,
        invalid_record("rotation recovery exceeded its transition limit"),
    ))
}
