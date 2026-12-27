//! The debt of a staged transaction.

use super::*;

pub(super) fn stage_transaction_debt(
    cache_root: &Path,
    repository: &str,
) -> io::Result<Option<RotationDebt>> {
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if read_component(
        root.as_raw_fd(),
        &RotationDebt::fresh_stage_intent_scratch_component(repository)?,
    )?
    .is_some()
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::fresh_stage_proof_scratch_component(repository)?,
        )?
        .is_some()
    {
        return Err(invalid_record(
            "unpublished fresh-stage scratch has no durable journal row",
        ));
    }
    if let Some(proof) = read_fresh_stage_proof(&root, repository)? {
        if let Some(error) =
            unproven_renumbered_record(&proof.debt.cache_root, &root_identity, "fresh-stage proof")
        {
            return Err(error);
        }
        if !proof.debt.cache_root.same_directory(&root_identity)
            || proof.debt.repository != repository
        {
            return Err(invalid_record(
                "fresh-stage proof does not match its location",
            ));
        }
        validate_fresh_stage_state(&root, &proof)?;
        return Ok(Some(proof.debt));
    }
    if let Some(intent) = read_fresh_stage_intent(&root, repository)? {
        if let Some(error) = unproven_renumbered_record(
            &intent.debt.cache_root,
            &root_identity,
            "fresh-stage intent",
        ) {
            return Err(error);
        }
        if !intent.debt.cache_root.same_directory(&root_identity)
            || intent.debt.repository != repository
        {
            return Err(invalid_record(
                "fresh-stage intent does not match its location",
            ));
        }
        return Ok(Some(intent.debt));
    }
    let stage_name = RotationDebt::fresh_stage_component(repository)?;
    if entry_exists(root.as_raw_fd(), &stage_name)? {
        return Err(invalid_record(
            "unowned fresh-stage directory has no durable intent",
        ));
    }
    Ok(None)
}
