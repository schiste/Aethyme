//! Preparing, publishing and promoting the tree witness.

use super::*;

pub(super) fn prepare_tree_witness(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<RetiredTreeWitness> {
    validate_root()?;
    retained.debt.validate()?;
    let root = open_cache_root(cache_root)?;
    verify_retained_sidecar(&root, retained)?;
    let step = recovery_step_at(&root, &retained.debt)?;
    let (store_name, is_original_at_current) = match step {
        RecoveryStep::RenameOriginalStore => (component(&retained.debt.repository)?, true),
        RecoveryStep::RemoveRetiredStore => (component(&retained.debt.retired_component)?, false),
        _ => return Err(invalid_record("rotation has no removable original tree")),
    };
    let directory = open_directory_at(root.as_raw_fd(), &store_name)?;
    let directory_identity = identity_for_directory(&directory)?;
    if !directory_identity.same_directory(&retained.debt.original_store)
        || !directory_identity.same_filesystem(&retained.debt.cache_root)
    {
        return Err(invalid_record(
            "rotation tree identity changed before witness setup",
        ));
    }

    let witness_name = retained.debt.tree_witness_component()?;
    let scratch_name = retained.debt.tree_witness_scratch_component()?;
    let bytes = encode(&retained.debt)?;
    let witness = read_component(directory.as_raw_fd(), &witness_name)?;
    let scratch = read_component(directory.as_raw_fd(), &scratch_name)?;

    if let Some(witness) = witness {
        if scratch.is_some() || witness.bytes != bytes {
            return Err(invalid_record(
                "retired cache has an ambiguous or mismatched debt witness",
            ));
        }
    } else {
        let scratch = match scratch {
            Some(scratch) => {
                if !is_original_at_current
                    && !directory_contains_only(&directory, Some(&scratch_name))?
                {
                    return Err(invalid_record(
                        "missing retired-tree witness is not the only remaining entry",
                    ));
                }
                if scratch.bytes != bytes {
                    verify_named_rotation_tree(
                        &root,
                        retained,
                        step,
                        &store_name,
                        &directory_identity,
                    )?;
                    validate_root()?;
                    remove_scratch(directory.as_raw_fd(), &scratch_name, &scratch)?;
                    directory.sync_all()?;
                    None
                } else {
                    Some(scratch)
                }
            }
            None => None,
        };

        if let Some(scratch) = scratch {
            promote_tree_witness(
                TreeWitnessTarget {
                    root: &root,
                    retained,
                    step,
                    store_name: &store_name,
                    directory: &directory,
                    directory_identity: &directory_identity,
                },
                &scratch_name,
                &witness_name,
                &bytes,
                &scratch,
                validate_root,
            )?;
        } else {
            if !is_original_at_current && !directory_is_empty(&directory)? {
                return Err(invalid_record(
                    "missing witness in a nonempty retired cache tree",
                ));
            }
            publish_tree_witness(
                TreeWitnessTarget {
                    root: &root,
                    retained,
                    step,
                    store_name: &store_name,
                    directory: &directory,
                    directory_identity: &directory_identity,
                },
                &scratch_name,
                &witness_name,
                &bytes,
                validate_root,
            )?;
        }
    }

    verify_named_rotation_tree(&root, retained, step, &store_name, &directory_identity)?;
    let final_witness = read_component(directory.as_raw_fd(), &witness_name)?
        .ok_or_else(|| invalid_record("retired cache debt witness disappeared"))?;
    if final_witness.bytes != bytes
        || read_component(directory.as_raw_fd(), &scratch_name)?.is_some()
    {
        return Err(invalid_record("retired cache debt witness changed"));
    }
    Ok(RetiredTreeWitness {
        component: witness_name
            .to_str()
            .map_err(|_| invalid_record("witness component is not UTF-8"))?
            .to_owned(),
        bytes,
        directory: directory_identity,
    })
}

#[derive(Clone, Copy)]
struct TreeWitnessTarget<'a> {
    pub(super) root: &'a File,
    pub(super) retained: &'a RetainedRotationDebt,
    pub(super) step: RecoveryStep,
    pub(super) store_name: &'a CStr,
    pub(super) directory: &'a File,
    pub(super) directory_identity: &'a DirectoryIdentity,
}

fn publish_tree_witness(
    target: TreeWitnessTarget<'_>,
    scratch_name: &CStr,
    witness_name: &CStr,
    bytes: &[u8],
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let TreeWitnessTarget {
        root,
        retained,
        step,
        store_name,
        directory,
        directory_identity,
    } = target;
    verify_named_rotation_tree(root, retained, step, store_name, directory_identity)?;
    validate_root()?;
    let mut scratch = create_regular_exclusive(directory.as_raw_fd(), scratch_name)?;
    validate_root()?;
    scratch.write_all(bytes)?;
    scratch.sync_all()?;
    let metadata = scratch.metadata()?;
    if !is_private_owned_file(&metadata) || metadata.len() != bytes.len() as u64 {
        return Err(invalid_record(
            "new retired-tree witness scratch is invalid",
        ));
    }
    let identity = FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    drop(scratch);

    verify_named_rotation_tree(root, retained, step, store_name, directory_identity)?;
    let checked = read_component(directory.as_raw_fd(), scratch_name)?
        .ok_or_else(|| invalid_record("retired-tree witness scratch disappeared"))?;
    if checked.identity != identity || checked.bytes != bytes {
        return Err(invalid_record("retired-tree witness scratch changed"));
    }
    ensure_component_identity(directory.as_raw_fd(), scratch_name, identity)?;
    directory.sync_all()?;
    validate_root()?;
    rename_noreplace(
        directory.as_raw_fd(),
        scratch_name,
        directory.as_raw_fd(),
        witness_name,
    )?;
    directory.sync_all()?;
    verify_tree_witness_bytes(directory, witness_name, bytes)
}

fn promote_tree_witness(
    target: TreeWitnessTarget<'_>,
    scratch_name: &CStr,
    witness_name: &CStr,
    bytes: &[u8],
    expected: &ReadComponent,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let TreeWitnessTarget {
        root,
        retained,
        step,
        store_name,
        directory,
        directory_identity,
    } = target;
    verify_named_rotation_tree(root, retained, step, store_name, directory_identity)?;
    let scratch = read_component(directory.as_raw_fd(), scratch_name)?
        .ok_or_else(|| invalid_record("retired-tree witness scratch disappeared"))?;
    if scratch.identity != expected.identity || scratch.bytes != bytes {
        return Err(invalid_record("retired-tree witness scratch is ambiguous"));
    }
    ensure_component_identity(directory.as_raw_fd(), scratch_name, scratch.identity)?;
    directory.sync_all()?;
    validate_root()?;
    rename_noreplace(
        directory.as_raw_fd(),
        scratch_name,
        directory.as_raw_fd(),
        witness_name,
    )?;
    directory.sync_all()?;
    verify_tree_witness_bytes(directory, witness_name, bytes)
}
