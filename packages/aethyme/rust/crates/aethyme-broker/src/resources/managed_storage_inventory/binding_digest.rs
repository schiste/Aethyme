//! The digest of a root-set binding.

use super::*;

pub(super) fn root_set_binding_digest(repository: &str, roots: &[RootBinding]) -> String {
    let mut digest = Sha256::new();
    digest.update(b"aethyme-managed-storage-root-set-binding-v1\0");
    update_root_set_hash_component(&mut digest, repository.as_bytes());
    digest.update((roots.len() as u64).to_le_bytes());
    for root in roots {
        update_root_set_hash_component(&mut digest, root.materialization().as_bytes());
        update_root_set_hash_component(&mut digest, root.filesystem_id().as_bytes());
        update_root_set_hash_component(&mut digest, root.root_identity().as_bytes());
    }
    format!("{:x}", digest.finalize())
}

pub(super) fn update_root_set_hash_component(digest: &mut Sha256, value: &[u8]) {
    digest.update((value.len() as u64).to_le_bytes());
    digest.update(value);
}

pub(super) fn validate_unique_root_instance(
    receipts: &[ManagedStorageRootInventoryReceipt],
    root_instance_id: &str,
) -> Result<(), HostResourceError> {
    if receipts
        .iter()
        .any(|receipt| receipt.root_instance_id == root_instance_id)
    {
        return Err(managed_storage_refusal(
            "managed_storage_root_set_overlap",
            "selected materialization roots resolve to the same directory instance",
        ));
    }
    Ok(())
}
