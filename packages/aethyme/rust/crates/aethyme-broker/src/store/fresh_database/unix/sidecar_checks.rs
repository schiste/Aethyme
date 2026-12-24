//! Check sidecar files.

use super::*;

pub(super) fn lstat_optional(path: &Path) -> Result<Option<Metadata>, BrokerError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(io_error(path, source)),
    }
}

pub(super) fn check_sidecars(db_path: &Path, allow_present: bool) -> Result<(), BrokerError> {
    for suffix in ["-journal", "-wal", "-shm"] {
        let sidecar = append_suffix(db_path, suffix);
        if lstat_optional(&sidecar)?.is_some() && !allow_present {
            return Err(refusal(format!(
                "fresh database has an unexpected SQLite sidecar: {}",
                sidecar.display()
            )));
        }
    }
    Ok(())
}

/// Existing databases may legitimately have SQLite journal sidecars, but
/// SQLite must not be allowed to follow an unsafe name before we inspect
/// the database header. These files are mutable while another connection
/// is live, so this checks only their named/opened identity and permissions
/// rather than reading their contents.
pub(super) fn check_existing_sidecars(paths: &DbPaths, db_path: &Path) -> Result<(), BrokerError> {
    verify_parent(paths)?;
    for suffix in ["-journal", "-wal", "-shm"] {
        let sidecar = append_suffix(db_path, suffix);
        let settle_by = std::time::Instant::now() + SIDECAR_SETTLE_LIMIT;
        while let Some(changed) = check_existing_sidecar(&sidecar)? {
            if std::time::Instant::now() >= settle_by {
                return Err(changed);
            }
            std::thread::sleep(SIDECAR_RECHECK_PAUSE);
        }
    }
    verify_parent(paths)
}

/// One pass over one sidecar. `Ok(None)` means it is absent or safe;
/// `Ok(Some(refusal))` means the name moved during the pass, which is what
/// SQLite does when another process's last connection closes (it unlinks
/// the WAL and SHM files) or a new one recreates them. The caller checks
/// the current name again and refuses only if it never settles. Anything
/// unsafe about the file a name currently resolves to still refuses at once.
fn check_existing_sidecar(sidecar: &Path) -> Result<Option<BrokerError>, BrokerError> {
    let moved = |stage, violation: SidecarMetadataViolation| {
        let refusal = sidecar_check_refusal(stage, sidecar, violation);
        if matches!(
            violation,
            SidecarMetadataViolation::ZeroLinks | SidecarMetadataViolation::IdentityChanged
        ) {
            Ok(Some(refusal))
        } else {
            Err(refusal)
        }
    };
    let Some(before) = lstat_optional(sidecar)? else {
        return Ok(None);
    };
    if let Some(violation) = sidecar_metadata_violation(&before) {
        return moved(SidecarCheckStage::Lstat, violation);
    }
    let expected = file_identity(&before);
    let mut failure_code = None;
    let (_file, opened) = match SqliteProbeFile::open_recording_code(
        sidecar,
        SQLITE_PROBE_SIDECAR,
        "SQLite sidecar",
        &mut failure_code,
    ) {
        Ok(opened) => opened,
        Err(error) => {
            let still_there =
                lstat_optional(sidecar)?.is_some_and(|current| file_identity(&current) == expected);
            // The unlink and recreation can reuse the same inode between
            // snapshots. A transient CANTOPEN is therefore inconclusive
            // even if the name has the same identity afterward. Retry the
            // entire guard; persistent errors still fail at the deadline.
            return if !still_there || failure_code == Some(rusqlite::ffi::SQLITE_CANTOPEN) {
                Ok(Some(error))
            } else {
                Err(error)
            };
        }
    };
    if let Some(violation) = sidecar_snapshot_violation(&opened, expected) {
        return moved(SidecarCheckStage::Opened, violation);
    }
    let Some(named) = lstat_optional(sidecar)? else {
        return Ok(Some(sidecar_check_refusal(
            SidecarCheckStage::Named,
            sidecar,
            SidecarMetadataViolation::IdentityChanged,
        )));
    };
    if let Some(violation) = sidecar_snapshot_violation(&named, expected) {
        return moved(SidecarCheckStage::Named, violation);
    }
    Ok(None)
}
