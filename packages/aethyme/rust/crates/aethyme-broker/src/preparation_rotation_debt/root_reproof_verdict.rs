//! Whether a renumbered cache root is the recorded one.

use super::*;

/// What the parent root marker shows about a cache root, read through the
/// parent's own directory handle. The marker reader already requires the
/// marker to name the parent's path and live inode, so neither is repeated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RootMarkerEvidence {
    /// Identity the marker saved for the parent when it was written.
    pub(super) saved_parent: DirectoryIdentity,
    /// The parent directory the marker was read through, now.
    pub(super) live_parent: DirectoryIdentity,
    /// The host-resource database the marker binds the cache root to.
    pub(super) coordinator_db_path: PathBuf,
}

/// Decide whether a journal row whose saved root identity differs from the
/// live root still names the same directory. `Ok` names the rule that proves
/// it; `Err` names the first condition that failed. Every condition is needed:
/// - the live volume UUID is known (otherwise the exact comparison stays);
/// - the inode is unchanged;
/// - no debt rows are pending (their payloads also name the old identity);
/// - and either the volume UUID recorded for this exact saved identity equals
///   the live one, or, for a row recorded before bindings existed, the parent
///   root marker, whose random nonce names this cache root, binds it to this
///   coordinator database and saved the same device number and filesystem ID
///   as the journal row, and the live parent shares the live root's
///   filesystem.
///
/// On macOS a device number and filesystem ID name a disk slot and a
/// filesystem type, not a mount epoch. The legacy rule therefore only shows
/// that the marker and the row were written while the drive had the same
/// slot; it fails closed when the drive had another slot between creating the
/// cache root and writing the row. It cannot tell apart a different volume
/// carrying a byte copy of this marker (same nonce, same inode numbers); only
/// reproducible cache contents are at stake there.
pub(super) fn renumbered_root_decision(
    saved: &DirectoryIdentity,
    live: &DirectoryIdentity,
    debt_rows: i64,
    bound_volume: Option<[u8; 16]>,
    live_volume: Option<[u8; 16]>,
    marker: Option<&RootMarkerEvidence>,
    coordinator_db: &Path,
) -> Result<&'static str, &'static str> {
    let Some(live_volume) = live_volume else {
        return Err(LIVE_VOLUME_UNKNOWN);
    };
    if saved.inode != live.inode {
        return Err(ROOT_INODE_DIFFERS);
    }
    if debt_rows != 0 {
        return Err("rotation debt rows are pending and name the old identity");
    }
    if let Some(bound) = bound_volume {
        return if crate::volume_identity::same_volume(
            Some(bound),
            saved.device,
            Some(live_volume),
            live.device,
        ) {
            Ok(ROOT_REPROOF_VOLUME_UUID)
        } else {
            Err(ROOT_VOLUME_DIFFERS)
        };
    }
    let Some(marker) = marker else {
        return Err(NO_ROOT_MARKER);
    };
    if marker.coordinator_db_path != coordinator_db {
        return Err(MARKER_OTHER_COORDINATOR);
    }
    if !marker.saved_parent.same_filesystem(saved) {
        return Err(MARKER_OTHER_SLOT);
    }
    if !marker.live_parent.same_filesystem(live) {
        return Err(MARKER_SPLIT_FILESYSTEM);
    }
    Ok(ROOT_REPROOF_LEGACY_MARKER)
}

/// A row whose saved identity equals the live root exactly: when a volume UUID
/// was recorded for it and the live UUID is known, they must be equal, because
/// on macOS a different disk mounted at the same slot can show the same device
/// number, filesystem ID and inode number. Without a recorded UUID, or with an
/// unknown live UUID, the exact identity match decides, as before.
pub(super) fn exact_root_volume_decision(
    bound_volume: Option<[u8; 16]>,
    live_volume: Option<[u8; 16]>,
) -> Result<(), &'static str> {
    match (bound_volume, live_volume) {
        (Some(bound), Some(live)) if bound != live => Err(ROOT_VOLUME_DIFFERS),
        _ => Ok(()),
    }
}

/// Read the parent root marker that names `cache_root` as its nonce child.
pub(super) fn root_marker_evidence(cache_root: &Path) -> io::Result<Option<RootMarkerEvidence>> {
    let (Some(parent), Some(name)) = (cache_root.parent(), cache_root.file_name()) else {
        return Ok(None);
    };
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    let directory = open_real_directory_chain(parent, deadline)?;
    let live_parent = identity_for_directory(&directory)?;
    let marker_name = component(PREPARATION_ROOT_MARKER)?;
    let Some(read) = read_component(directory.as_raw_fd(), &marker_name)? else {
        return Ok(None);
    };
    let marker = decode_preparation_cache_root_marker(&read.bytes, parent, &live_parent)?;
    let child = preparation_cache_child_component(&marker.nonce)?;
    if child.to_bytes() != name.as_bytes() {
        return Ok(None);
    }
    Ok(Some(RootMarkerEvidence {
        saved_parent: marker.root_identity,
        live_parent,
        coordinator_db_path: marker.coordinator_db_path,
    }))
}
