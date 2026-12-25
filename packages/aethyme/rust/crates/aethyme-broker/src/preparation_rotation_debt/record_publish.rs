//! Publishing and restoring debt records.

use super::*;

pub(crate) fn publish_with_root_guard(
    cache_root: &Path,
    proposed: RotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<RetainedRotationDebt> {
    proposed.validate()?;
    validate_root()?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&proposed.cache_root) {
        return Err(invalid_record("cache root changed before debt publication"));
    }
    let current_name = component(&proposed.repository)?;
    let current_store =
        directory_identity_at(root.as_raw_fd(), &current_name)?.ok_or_else(|| {
            invalid_record("original cache store disappeared before debt publication")
        })?;
    if !current_store.same_directory(&proposed.original_store) {
        return Err(invalid_record(
            "original cache store changed before debt publication",
        ));
    }

    let committed_name = RotationDebt::record_component(&proposed.repository)?;
    let scratch_name = RotationDebt::scratch_component(&proposed.repository)?;
    let retired_name = component(&proposed.retired_component)?;
    if entry_exists(root.as_raw_fd(), &retired_name)? {
        return Err(invalid_record("retired cache path already exists"));
    }

    let committed = read_component(root.as_raw_fd(), &committed_name)?;
    let scratch = read_component(root.as_raw_fd(), &scratch_name)?;
    if let Some(existing) = committed {
        let retained = decode_retained(existing, &proposed.repository, &root_identity)?;
        if retained.debt.original_store != proposed.original_store {
            return Err(invalid_record(
                "a different rotation debt is already recorded",
            ));
        }
        if scratch.is_some() {
            return Err(invalid_record(
                "committed rotation witness conflicts with an unpublished scratch",
            ));
        }
        return Ok(retained);
    }

    if let Some(scratch) = scratch {
        match serde_json::from_slice::<RotationDebt>(&scratch.bytes) {
            Ok(debt) => {
                debt.validate()?;
                if debt.repository != proposed.repository
                    || !debt.cache_root.same_directory(&root_identity)
                    || debt.original_store != proposed.original_store
                    || scratch.bytes != encode(&debt)?
                {
                    return Err(invalid_record(
                        "scratch rotation witness does not match the unchanged source store",
                    ));
                }
                ensure_original_source_unchanged(
                    root.as_raw_fd(),
                    &proposed,
                    &current_name,
                    &retired_name,
                    &committed_name,
                )?;
                ensure_fresh_stage_with_root_guard(cache_root, &proposed, false, validate_root)?;
                ensure_original_source_unchanged(
                    root.as_raw_fd(),
                    &proposed,
                    &current_name,
                    &retired_name,
                    &committed_name,
                )?;
                ensure_component_identity(root.as_raw_fd(), &scratch_name, scratch.identity)?;
                validate_root()?;
                rename_noreplace(
                    root.as_raw_fd(),
                    &scratch_name,
                    root.as_raw_fd(),
                    &committed_name,
                )?;
                root.sync_all()?;
                let file = read_component(root.as_raw_fd(), &committed_name)?
                    .ok_or_else(|| invalid_record("published rotation witness disappeared"))?;
                if file.identity != scratch.identity || file.bytes != scratch.bytes {
                    return Err(invalid_record("published rotation witness was replaced"));
                }
                return decode_retained(file, &proposed.repository, &root_identity);
            }
            Err(_) => {
                // A syntactically incomplete scratch was never published, so
                // rotation could not have started. Revalidate source and all
                // publication names before reclaiming this exact private file.
                ensure_original_source_unchanged(
                    root.as_raw_fd(),
                    &proposed,
                    &current_name,
                    &retired_name,
                    &committed_name,
                )?;
                validate_root()?;
                remove_scratch(root.as_raw_fd(), &scratch_name, &scratch)?;
                root.sync_all()?;
            }
        }
    }

    ensure_original_source_unchanged(
        root.as_raw_fd(),
        &proposed,
        &current_name,
        &retired_name,
        &committed_name,
    )?;
    ensure_fresh_stage_with_root_guard(cache_root, &proposed, false, validate_root)?;
    ensure_original_source_unchanged(
        root.as_raw_fd(),
        &proposed,
        &current_name,
        &retired_name,
        &committed_name,
    )?;
    let bytes = encode(&proposed)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(invalid_record("rotation debt exceeds its size limit"));
    }
    validate_root()?;
    let mut scratch = create_regular_exclusive(root.as_raw_fd(), &scratch_name)?;
    validate_root()?;
    scratch.write_all(&bytes)?;
    scratch.sync_all()?;
    let metadata = scratch.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || !is_private_owned_file(&metadata)
        || metadata.len() != bytes.len() as u64
    {
        return Err(invalid_record(
            "scratch rotation witness changed while writing",
        ));
    }
    let identity = FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    drop(scratch);
    ensure_original_source_unchanged(
        root.as_raw_fd(),
        &proposed,
        &current_name,
        &retired_name,
        &committed_name,
    )?;
    ensure_component_identity(root.as_raw_fd(), &scratch_name, identity)?;
    validate_root()?;
    rename_noreplace(
        root.as_raw_fd(),
        &scratch_name,
        root.as_raw_fd(),
        &committed_name,
    )?;
    root.sync_all()?;
    let file = read_component(root.as_raw_fd(), &committed_name)?
        .ok_or_else(|| invalid_record("published rotation witness disappeared"))?;
    if file.identity != identity || file.bytes != bytes {
        return Err(invalid_record("published rotation witness was replaced"));
    }
    decode_retained(file, &proposed.repository, &root_identity)
}

/// Restore the cache-root witness from a previously committed external
/// journal row. The external row is the durable publication authority when a
/// crash occurred before the in-cache witness was published or after it was
/// cleared. The caller holds the repository's exclusive preparation lease.
pub(super) fn restore_from_journal_with_root_guard(
    cache_root: &Path,
    debt: &RotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<RetainedRotationDebt> {
    debt.validate()?;
    validate_root()?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&debt.cache_root) {
        return Err(invalid_record("cache root changed before journal recovery"));
    }
    match recovery_step_at(&root, debt)? {
        RecoveryStep::ClearCompletedDebt => {}
        RecoveryStep::Conflict => {
            return Err(invalid_record(
                "journal rotation debt conflicts with current cache state",
            ));
        }
        RecoveryStep::RenameOriginalStore
        | RecoveryStep::RemoveRetiredStore
        | RecoveryStep::CreateFreshStore => {}
    }

    let committed_name = RotationDebt::record_component(&debt.repository)?;
    let scratch_name = RotationDebt::scratch_component(&debt.repository)?;
    let bytes = encode(debt)?;
    if let Some(existing) = read_component(root.as_raw_fd(), &committed_name)? {
        let retained = decode_retained(existing, &debt.repository, &root_identity)?;
        if retained.debt != *debt || read_component(root.as_raw_fd(), &scratch_name)?.is_some() {
            return Err(invalid_record(
                "journal rotation witness conflicts with in-cache state",
            ));
        }
        return Ok(retained);
    }

    if let Some(scratch) = read_component(root.as_raw_fd(), &scratch_name)? {
        if scratch.bytes == bytes
            && decode_retained(
                ReadComponent {
                    bytes: scratch.bytes.clone(),
                    identity: scratch.identity,
                },
                &debt.repository,
                &root_identity,
            )
            .is_ok()
        {
            ensure_component_identity(root.as_raw_fd(), &scratch_name, scratch.identity)?;
            if recovery_step_at(&root, debt)? == RecoveryStep::Conflict {
                return Err(invalid_record(
                    "journal recovery state changed before scratch promotion",
                ));
            }
            validate_root()?;
            rename_noreplace(
                root.as_raw_fd(),
                &scratch_name,
                root.as_raw_fd(),
                &committed_name,
            )?;
            root.sync_all()?;
            let file = read_component(root.as_raw_fd(), &committed_name)?
                .ok_or_else(|| invalid_record("restored rotation witness disappeared"))?;
            if file.identity != scratch.identity || file.bytes != bytes {
                return Err(invalid_record("restored rotation witness was replaced"));
            }
            return decode_retained(file, &debt.repository, &root_identity);
        }
        // The external row is the exact published intent. A private
        // incomplete scratch file has no authority and can be discarded only
        // after the root and expected recovery state still match.
        if recovery_step_at(&root, debt)? == RecoveryStep::Conflict {
            return Err(invalid_record(
                "journal recovery state changed before scratch cleanup",
            ));
        }
        validate_root()?;
        remove_scratch(root.as_raw_fd(), &scratch_name, &scratch)?;
        root.sync_all()?;
    }

    let step = recovery_step_at(&root, debt)?;
    if matches!(
        step,
        RecoveryStep::Conflict | RecoveryStep::ClearCompletedDebt
    ) {
        return Err(invalid_record(
            "journal recovery state changed before witness creation",
        ));
    }
    validate_root()?;
    let mut scratch = create_regular_exclusive(root.as_raw_fd(), &scratch_name)?;
    validate_root()?;
    scratch.write_all(&bytes)?;
    scratch.sync_all()?;
    let metadata = scratch.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || !is_private_owned_file(&metadata)
        || metadata.len() != bytes.len() as u64
    {
        return Err(invalid_record(
            "restored rotation scratch changed while writing",
        ));
    }
    let identity = FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    drop(scratch);
    if recovery_step_at(&root, debt)? != step {
        return Err(invalid_record(
            "journal recovery state changed before witness publication",
        ));
    }
    ensure_component_identity(root.as_raw_fd(), &scratch_name, identity)?;
    validate_root()?;
    rename_noreplace(
        root.as_raw_fd(),
        &scratch_name,
        root.as_raw_fd(),
        &committed_name,
    )?;
    root.sync_all()?;
    let file = read_component(root.as_raw_fd(), &committed_name)?
        .ok_or_else(|| invalid_record("restored rotation witness disappeared"))?;
    if file.identity != identity || file.bytes != bytes {
        return Err(invalid_record("restored rotation witness was replaced"));
    }
    decode_retained(file, &debt.repository, &root_identity)
}
