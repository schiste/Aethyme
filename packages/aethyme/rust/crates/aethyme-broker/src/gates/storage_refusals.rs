//! Refusals for lack of storage.

use super::*;

pub(super) fn gate_storage_refusal_with(
    probes: &[GateStorageProbe],
    mut unavailable: impl FnMut(&Path) -> Option<String>,
    mut device_for: impl FnMut(&Path) -> Option<u64>,
    mut headroom_for: impl FnMut(&Path) -> Option<crate::disk_headroom::DiskHeadroom>,
) -> Option<String> {
    let mut known_devices = std::collections::HashSet::new();
    for probe in probes {
        if let Some(reason) = unavailable(&probe.path) {
            return Some(format!(
                "{} storage at {} is unavailable: {reason}",
                probe.label,
                probe.path.display()
            ));
        }

        let device = device_for(&probe.path);
        if device.is_some_and(|device| !known_devices.insert(device)) {
            continue;
        }
        let headroom = headroom_for(&probe.path);
        if let Some(reason) = crate::disk_headroom::refusal_with_headroom(
            headroom.map(|reading| reading.bytes),
            headroom.and_then(|reading| reading.inodes),
            crate::DEFAULT_GATE_HEADROOM_BYTES,
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
        ) {
            return Some(format!(
                "{} storage at {} is below the gate reserve: {reason}",
                probe.label,
                probe.path.display()
            ));
        }
    }
    None
}

pub(super) fn gate_storage_admission_refusal(
    store: &BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gate: &Gate,
    storage: GateStorageLocations,
) -> Option<String> {
    if gate.managed_cache.is_some() && storage.gate_cache_dir().is_none() {
        return Some(
            "the broker's captured host cache directory is unavailable for this managed cache"
                .into(),
        );
    }
    if (!gate.resources.is_empty() || gate.managed_cache.is_some())
        && let Err(error) = storage.resource_db_path()
    {
        return Some(format!(
            "host resource database storage is unavailable: {error}"
        ));
    }
    let probes = gate_storage_probes(main_root, store.db_path(), checkout, gate, storage);
    gate_storage_refusal(main_root, &probes)
}

pub(super) fn broker_database_storage_refusal(
    store: &BrokerStore,
    main_root: &Path,
) -> Option<String> {
    let path = store.db_path().parent().unwrap_or(main_root).to_path_buf();
    if let Some(reason) = crate::verification::removable_volume_unavailable_reason(&path) {
        return Some(format!(
            "broker database storage at {} is unavailable: {reason}",
            path.display()
        ));
    }
    let Some(headroom) = crate::disk_headroom::available_headroom_at_or_above_for(main_root, &path)
    else {
        return Some(format!(
            "broker database storage headroom could not be measured at {}",
            path.display()
        ));
    };
    crate::disk_headroom::refusal_with_headroom(
        Some(headroom.bytes),
        headroom.inodes,
        crate::DEFAULT_GATE_HEADROOM_BYTES,
        crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
    )
    .map(|reason| {
        format!(
            "broker database storage at {} is below the gate reserve: {reason}",
            path.display()
        )
    })
}
