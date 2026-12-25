//! Deciding whether a saved context still names the live repository.

use super::*;

/// Same-volume decision for one group of objects that share a volume.
/// `Ok(true)`: the devices differ and the recorded UUID proves the volume.
fn volume_group_decision(
    object: &'static str,
    devices_match: bool,
    saved_volume: Option<[u8; 16]>,
    live_volume: Option<[u8; 16]>,
) -> Result<bool, String> {
    if devices_match {
        return match (saved_volume, live_volume) {
            (Some(saved), Some(live)) if saved != live => Err(format!(
                "{object}: the device matches but the recorded volume UUID names another volume; \
                 {REVIEW_HINT}"
            )),
            _ => Ok(false),
        };
    }
    let Some(live_volume) = live_volume else {
        return Err(format!(
            "{object}: the device differs and the live volume UUID is unknown"
        ));
    };
    let Some(saved_volume) = saved_volume else {
        return Err(format!(
            "{object}: the device differs and no volume UUIDs are recorded for this context; \
             {REVIEW_HINT}"
        ));
    };
    if saved_volume == live_volume {
        Ok(true)
    } else {
        Err(format!(
            "{object}: the device differs and its recorded volume UUID names another volume"
        ))
    }
}

/// Decide whether a saved context still names the live runtime directory,
/// singleton lock, job database and repository. `Ok(None)`: every saved
/// field matches as before; `Ok(Some)` names the rule that proves renumbered
/// devices; `Err` names the first condition that failed. Paths, the
/// repository UUID and every inode must always match. A device number is
/// assigned at mount time and macOS renumbers an external volume when it
/// returns in another disk slot, so a differing device is accepted only when
/// the live volume UUID is known and equals the one recorded with this exact
/// context; otherwise the exact device comparison stays. With equal devices a
/// recorded UUID naming another volume is refused too: a different disk in
/// the same slot can repeat device and inode numbers.
pub(super) fn context_identity_decision(
    saved: &Context,
    saved_volumes: Option<&ContextVolumes>,
    live_directory: DirectoryIdentity,
    live_repository: &Repository,
    live_database: FileIdentity,
    live_volumes: &ContextVolumes,
) -> Result<Option<&'static str>, ContextRefusal> {
    let saved_repository = &saved.repository;
    if saved_repository.root != live_repository.root
        || saved_repository.common_dir != live_repository.common_dir
        || saved_repository.broker_database != live_repository.broker_database
        || saved_repository.uuid != live_repository.uuid
    {
        return Err(ContextRefusal::identity(
            "the repository root, common directory, broker database path or repository UUID differs",
        ));
    }
    if saved_repository.root_identity.inode != live_repository.root_identity.inode
        || saved_repository.common_identity.inode != live_repository.common_identity.inode
    {
        return Err(ContextRefusal::identity(
            "the repository root or common Git directory inode differs",
        ));
    }
    if saved.directory.inode != live_directory.inode
        || saved.directory.lock_inode != live_directory.lock_inode
        || saved.database.inode != live_database.inode
    {
        return Err(ContextRefusal::identity(
            "the runtime directory, singleton lock or job database inode differs",
        ));
    }
    let saved_runtime = [
        saved.directory.device,
        saved.directory.lock_device,
        saved.database.device,
    ];
    let live_runtime = [
        live_directory.device,
        live_directory.lock_device,
        live_database.device,
    ];
    let runtime_renumbered = volume_group_decision(
        "the runtime directory",
        saved_runtime == live_runtime,
        saved_volumes.and_then(|volumes| volumes.runtime),
        live_volumes.runtime,
    )
    .map_err(ContextRefusal::volume)?;
    if runtime_renumbered
        && (saved_runtime
            .iter()
            .any(|device| *device != saved_runtime[0])
            || live_runtime.iter().any(|device| *device != live_runtime[0]))
    {
        return Err(ContextRefusal::volume(
            "the runtime directory, singleton lock and job database do not share one device".into(),
        ));
    }
    let root_renumbered = volume_group_decision(
        "the repository root",
        saved_repository.root_identity.device == live_repository.root_identity.device,
        saved_volumes.and_then(|volumes| volumes.root),
        live_volumes.root,
    )
    .map_err(ContextRefusal::volume)?;
    let common_renumbered = volume_group_decision(
        "the common Git directory",
        saved_repository.common_identity.device == live_repository.common_identity.device,
        saved_volumes.and_then(|volumes| volumes.common),
        live_volumes.common,
    )
    .map_err(ContextRefusal::volume)?;
    Ok((runtime_renumbered || root_renumbered || common_renumbered)
        .then_some(SERVICE_CONTEXT_REPROOF_VOLUME_UUID))
}
