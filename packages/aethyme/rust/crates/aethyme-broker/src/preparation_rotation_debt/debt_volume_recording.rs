//! Recording the volume a debt was observed on.

use super::*;

/// Record the stable volume UUID of a debt just journaled under the live
/// cache-root identity `root`, so a later recovery can re-prove the debt's
/// records after a device renumber. Best effort: without a known UUID (any
/// platform but macOS) nothing is recorded and the exact comparison stays.
pub(crate) fn record_debt_volume(
    resource_db: &Path,
    cache_root: &Path,
    repository: &str,
    payload: &[u8],
    root: &DirectoryIdentity,
) {
    let _span = crate::phase_telemetry::span("preparation_rotation_debt_volume_record");
    let Some(uuid) =
        crate::volume_identity::volume_identity(cache_root, root.device, root.inode).uuid()
    else {
        return;
    };
    bind_observed_debt_volume(resource_db, cache_root, repository, payload, root, uuid);
}

pub(super) fn bind_observed_debt_volume(
    resource_db: &Path,
    cache_root: &Path,
    repository: &str,
    payload: &[u8],
    root: &DirectoryIdentity,
    uuid: [u8; 16],
) {
    let Ok(root_bytes) = root.encode() else {
        return;
    };
    match super::super::rotation_journal::bind_debt_volume(
        resource_db,
        cache_root,
        repository,
        payload,
        &root_bytes,
        uuid,
        super::super::rotation_journal::ROOT_VOLUME_OBSERVED,
    ) {
        Ok(true) => {
            crate::phase_telemetry::add("preparation_rotation_debt_volume_recorded", Duration::ZERO)
        }
        Ok(false) => {}
        Err(error) => crate::warn_unrecorded::<(), _>(
            "record the preparation rotation debt volume",
            Err(error),
        ),
    }
}

/// The cache-root identity bytes a journal payload's debt saved.
pub(super) fn payload_cache_root_bytes(payload: &[u8]) -> Option<Vec<u8>> {
    serde_json::from_slice::<RotationDebt>(payload)
        .ok()?
        .cache_root
        .encode()
        .ok()
}

/// Whether an in-cache record of `repository` (committed witness, its
/// scratch, stage intent or stage proof) saved the cache-root identity
/// `saved`. Read only; any unreadable record counts as not naming it.
pub(super) fn in_cache_records_name(cache_root: &Path, repository: &str, saved: &[u8]) -> bool {
    let Ok(root) = open_cache_root(cache_root) else {
        return false;
    };
    let names_saved = |debt: &RotationDebt| {
        debt.cache_root
            .encode()
            .is_ok_and(|bytes| bytes.as_slice() == saved)
    };
    let read = |name: io::Result<CString>| -> Option<Vec<u8>> {
        read_component(root.as_raw_fd(), &name.ok()?)
            .ok()
            .flatten()
            .map(|file| file.bytes)
    };
    let witnesses = [
        read(RotationDebt::record_component(repository)),
        read(RotationDebt::scratch_component(repository)),
    ];
    if witnesses.iter().flatten().any(|bytes| {
        serde_json::from_slice::<RotationDebt>(bytes).is_ok_and(|debt| names_saved(&debt))
    }) {
        return true;
    }
    read(RotationDebt::fresh_stage_proof_component(repository)).is_some_and(|bytes| {
        serde_json::from_slice::<FreshStageProof>(&bytes)
            .is_ok_and(|proof| names_saved(&proof.debt))
    }) || read(RotationDebt::fresh_stage_intent_component(repository)).is_some_and(|bytes| {
        serde_json::from_slice::<FreshStageIntent>(&bytes)
            .is_ok_and(|intent| names_saved(&intent.debt))
    })
}
