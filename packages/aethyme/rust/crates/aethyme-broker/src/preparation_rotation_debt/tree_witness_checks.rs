//! Verifying the witness and the trees it names.

use super::*;

pub(super) fn verify_tree_witness(
    directory: &File,
    retained: &RetainedRotationDebt,
    expected: &RetiredTreeWitness,
) -> io::Result<()> {
    let name = retained.debt.tree_witness_component()?;
    if expected.component.as_bytes() != name.to_bytes()
        || !expected
            .directory
            .same_directory(&retained.debt.original_store)
    {
        return Err(invalid_record(
            "retired-tree witness binding is inconsistent",
        ));
    }
    verify_tree_witness_bytes(directory, &name, &expected.bytes)
}

pub(super) fn verify_tree_witness_bytes(
    directory: &File,
    name: &CStr,
    expected: &[u8],
) -> io::Result<()> {
    let file = read_component(directory.as_raw_fd(), name)?
        .ok_or_else(|| invalid_record("retired-tree witness disappeared"))?;
    if file.bytes != expected {
        return Err(invalid_record("retired-tree witness payload changed"));
    }
    Ok(())
}

pub(super) fn verify_retained_sidecar(
    root: &File,
    retained: &RetainedRotationDebt,
) -> io::Result<()> {
    retained.debt.validate()?;
    let root_identity = identity_for_directory(root)?;
    if !root_identity.same_directory(&retained.debt.cache_root) {
        return Err(invalid_record(
            "cache root changed during rotation recovery",
        ));
    }
    let committed_name = RotationDebt::record_component(&retained.debt.repository)?;
    let scratch_name = RotationDebt::scratch_component(&retained.debt.repository)?;
    let committed = read_component(root.as_raw_fd(), &committed_name)?
        .ok_or_else(|| invalid_record("committed rotation debt disappeared"))?;
    if committed.identity != retained.marker || committed.bytes != encode(&retained.debt)? {
        return Err(invalid_record("committed rotation debt changed"));
    }
    if read_component(root.as_raw_fd(), &scratch_name)?.is_some() {
        return Err(invalid_record(
            "unpublished sidecar scratch conflicts with committed rotation debt",
        ));
    }
    ensure_component_identity(root.as_raw_fd(), &committed_name, retained.marker)
}

pub(super) fn verify_named_rotation_tree(
    root: &File,
    retained: &RetainedRotationDebt,
    expected_step: RecoveryStep,
    store_name: &CStr,
    expected_identity: &DirectoryIdentity,
) -> io::Result<()> {
    verify_retained_sidecar(root, retained)?;
    if recovery_step_at(root, &retained.debt)? != expected_step {
        return Err(invalid_record(
            "rotation state changed during witness setup",
        ));
    }
    let named = directory_identity_at(root.as_raw_fd(), store_name)?
        .ok_or_else(|| invalid_record("rotation tree disappeared during witness setup"))?;
    if !named.same_directory(expected_identity) {
        return Err(invalid_record(
            "rotation tree name changed during witness setup",
        ));
    }
    Ok(())
}
