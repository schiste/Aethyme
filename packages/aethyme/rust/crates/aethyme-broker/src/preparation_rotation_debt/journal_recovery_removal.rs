//! The journal recovery pass, which removes what is finished.

use super::*;

pub(super) fn recover_with_journal_and_root_guard_inner(
    cache_root: &Path,
    resource_db: &Path,
    repository: &str,
    deadline: Instant,
    mut validate_root: impl FnMut() -> io::Result<()>,
) -> Result<RecoveryProgress, RecoveryError> {
    let mut progress = RecoveryProgress::default();
    validate_root().map_err(|source| recovery_error(progress, source))?;
    if Instant::now() >= deadline {
        return Err(recovery_error(progress, deadline_error()));
    }
    let root_identity = match DirectoryIdentity::capture(cache_root) {
        Ok(identity) => identity,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            let root_is_absent = match cache_root_absent_under_observed_parent(cache_root, deadline)
            {
                Ok(absent) => absent,
                Err(source) => return Err(recovery_error(progress, source)),
            };
            if !root_is_absent {
                return Err(recovery_error(
                    progress,
                    invalid_record("cache root changed while verifying its absence"),
                ));
            }
            match super::super::rotation_journal::probe(resource_db, cache_root, None) {
                Ok(None) | Ok(Some(super::super::rotation_journal::JournalProbe::NoDebt)) => {
                    return Ok(RecoveryProgress {
                        complete: true,
                        ..RecoveryProgress::default()
                    });
                }
                Ok(Some(super::super::rotation_journal::JournalProbe::Pending))
                | Ok(Some(super::super::rotation_journal::JournalProbe::Unknown)) => {
                    return Err(recovery_error(
                        progress,
                        invalid_record(
                            "cache root is absent while durable rotation debt is pending",
                        ),
                    ));
                }
                Err(source) => return Err(recovery_error(progress, source)),
            }
        }
        Err(source) => return Err(recovery_error(progress, source)),
    };
    let root_identity_bytes = root_identity
        .encode()
        .map_err(|source| recovery_error(progress, source))?;
    validate_root().map_err(|source| recovery_error(progress, source))?;
    let pending_root = reconcile_journal_root_volume(
        cache_root,
        resource_db,
        &root_identity,
        &root_identity_bytes,
    )
    .map_err(|source| recovery_error(progress, source))?;
    // Debts pending across a device renumber stay journaled under the root
    // identity they were published with until each one completes.
    let journal_root_bytes = pending_root.as_ref().map_or_else(
        || root_identity_bytes.clone(),
        |root| root.saved_bytes.clone(),
    );

    let mut journal_record = super::super::rotation_journal::load_record(
        resource_db,
        cache_root,
        &journal_root_bytes,
        repository,
    )
    .map_err(|source| recovery_error(progress, source))?;
    let volume_proof = prove_renumbered_debt_volume(
        cache_root,
        resource_db,
        repository,
        &root_identity,
        &root_identity_bytes,
        pending_root.as_ref(),
        journal_record
            .as_ref()
            .map(|record| record.payload.as_slice()),
    )
    .map_err(|source| recovery_error(progress, source))?;
    // Every identity comparison below, down to the last mutation, accepts the
    // proven old filesystem key of this volume; the scope ends with the call.
    let renumbered_scope = RenumberedVolumeScope::enter(volume_proof);
    if journal_record.is_none() {
        let retained =
            read(cache_root, repository).map_err(|source| recovery_error(progress, source))?;
        let had_sidecar = retained.is_some();
        let debt = match retained {
            Some(retained) => Some(retained.debt),
            None => stage_transaction_debt(cache_root, repository)
                .map_err(|source| recovery_error(progress, source))?,
        };
        let Some(debt) = debt else {
            if has_uncommitted_scratch(cache_root, repository)
                .map_err(|source| recovery_error(progress, source))?
            {
                return Err(recovery_error(
                    progress,
                    invalid_record("unpublished rotation scratch has no durable journal row"),
                ));
            }
            return recover_inner_with_root_guard(
                cache_root,
                repository,
                deadline,
                false,
                &mut validate_root,
            );
        };
        let payload = encode(&debt).map_err(|source| recovery_error(progress, source))?;
        validate_root().map_err(|source| recovery_error(progress, source))?;
        if had_sidecar {
            super::super::rotation_journal::publish_legacy(
                resource_db,
                cache_root,
                &journal_root_bytes,
                repository,
                &payload,
            )
        } else {
            super::super::rotation_journal::publish(
                resource_db,
                cache_root,
                &journal_root_bytes,
                repository,
                &payload,
            )
        }
        .map_err(|source| recovery_error(progress, source))?;
        journal_record = super::super::rotation_journal::load_record(
            resource_db,
            cache_root,
            &journal_root_bytes,
            repository,
        )
        .map_err(|source| recovery_error(progress, source))?;
    }
    let journal_record = journal_record.ok_or_else(|| {
        recovery_error(progress, invalid_record("rotation journal row disappeared"))
    })?;
    let protocol_version = journal_record.protocol_version;
    let fresh_store_identity = journal_record.fresh_store_identity;
    let payload = journal_record.payload;
    let debt = RotationDebt::from_journal_payload(cache_root, repository, &payload)
        .map_err(|source| recovery_error(progress, source))?;

    let proof = match fresh_store_identity.as_deref() {
        Some(expected_identity) => {
            let root =
                open_cache_root(cache_root).map_err(|source| recovery_error(progress, source))?;
            let proof = read_fresh_stage_proof(&root, repository)
                .map_err(|source| recovery_error(progress, source))?
                .ok_or_else(|| {
                    recovery_error(
                        progress,
                        invalid_record("journaled fresh-store identity has no root proof"),
                    )
                })?;
            if proof
                .fresh_store
                .encode()
                .map_err(|source| recovery_error(progress, source))?
                != expected_identity
            {
                return Err(recovery_error(
                    progress,
                    invalid_record("journaled fresh-store identity differs from its root proof"),
                ));
            }
            proof
                .validate(&debt)
                .map_err(|source| recovery_error(progress, source))?;
            validate_fresh_stage_state(&root, &proof)
                .map_err(|source| recovery_error(progress, source))?;
            proof
        }
        None => {
            let proof = ensure_fresh_stage_with_root_guard(
                cache_root,
                &debt,
                protocol_version == 2,
                &mut validate_root,
            )
            .map_err(|source| recovery_error(progress, source))?;
            let identity = proof
                .fresh_store
                .encode()
                .map_err(|source| recovery_error(progress, source))?;
            validate_root().map_err(|source| recovery_error(progress, source))?;
            super::super::rotation_journal::record_fresh_store_identity(
                resource_db,
                cache_root,
                &journal_root_bytes,
                repository,
                &payload,
                &identity,
            )
            .map_err(|source| recovery_error(progress, source))?;
            proof
        }
    };

    let retained =
        read(cache_root, repository).map_err(|source| recovery_error(progress, source))?;
    if let Some(retained) = retained {
        if retained.debt != debt {
            return Err(recovery_error(
                progress,
                invalid_record("in-cache rotation witness differs from its journal row"),
            ));
        }
    } else if recovery_step(cache_root, &debt).map_err(|source| recovery_error(progress, source))?
        != RecoveryStep::ClearCompletedDebt
    {
        restore_from_journal_with_root_guard(cache_root, &debt, &mut validate_root)
            .map_err(|source| recovery_error(progress, source))?;
    }

    progress =
        recover_inner_with_root_guard(cache_root, repository, deadline, true, &mut validate_root)?;
    if progress.complete {
        progress.found_debt = true;
        if let Err(source) = validate_root() {
            progress.complete = false;
            return Err(recovery_error(progress, source));
        }
        if let Err(source) = super::super::rotation_journal::complete_verified(
            resource_db,
            cache_root,
            &journal_root_bytes,
            repository,
            &payload,
            &proof
                .fresh_store
                .encode()
                .map_err(|source| recovery_error(progress, source))?,
        ) {
            progress.complete = false;
            return Err(recovery_error(progress, source));
        }
        if let Err(source) =
            clear_fresh_stage_proof_with_root_guard(cache_root, &proof, &mut validate_root)
        {
            progress.complete = false;
            return Err(recovery_error(progress, source));
        }
        drop(renumbered_scope);
        // No record of this debt remains to re-prove.
        crate::warn_unrecorded(
            "retire the preparation rotation debt volume binding",
            super::super::rotation_journal::forget_debt_volume(
                resource_db,
                cache_root,
                repository,
                &payload,
            ),
        );
        if journal_root_bytes != root_identity_bytes {
            // The last debt under the saved identity may be done: let the
            // root row move on to the live identity now rather than on the
            // next pass. A refusal here is reported by that next pass.
            crate::warn_unrecorded(
                "move the preparation rotation journal root on",
                reconcile_journal_root_volume(
                    cache_root,
                    resource_db,
                    &root_identity,
                    &root_identity_bytes,
                ),
            );
        }
    }
    Ok(progress)
}
