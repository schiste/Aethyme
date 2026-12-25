//! Restoring after a refresh, and removing exact files.

use super::*;

/// Remove `path` only when it holds exactly `bytes` (what a failed publish
/// may have left of the new record).
pub(super) fn remove_if_exact(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            if fs::read(path)? == bytes {
                fs::remove_file(path)?;
            }
            Ok(())
        }
        Ok(_) => Err(invalid("GC service record holds a non-file path")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) fn require_absent(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(invalid(
            "GC service restore found a file where the previous record goes",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Move an archived record back: anything exactly matching the failed new
/// record is dropped first, then the plan, then the unit, then the
/// receipts. A crash part-way leaves a plan without its unit, which
/// `broker status` advises about. Nothing that differs is overwritten: the
/// plan and unit refuse a conflict, and a receipt already in the directory
/// (a tick writes `last-error.json` without the installer claim) is newer,
/// so it is kept and the archived copy stays in the archive.
pub(super) fn restore_record(
    archive: &Path,
    directory: &Path,
    unit_path: &Path,
    fresh: Option<(&[u8], &[u8])>,
) -> io::Result<()> {
    let _span = crate::phase_telemetry::span("gc_service_record_restore");
    if let Some((plan_bytes, unit_bytes)) = fresh {
        remove_if_exact(&directory.join("plan.json"), plan_bytes)?;
        remove_if_exact(unit_path, unit_bytes)?;
    }
    let archived_file = |name: &str| -> io::Result<Option<PathBuf>> {
        let source = archive.join(name);
        match fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.is_file() => Ok(Some(source)),
            Ok(_) => Err(invalid("GC service archive holds a non-file path")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    };
    if let Some(source) = archived_file("plan.json")? {
        let target = directory.join("plan.json");
        require_absent(&target)?;
        fs::rename(&source, &target)?;
        fs::File::open(directory)?.sync_all()?;
    }
    if let Some(source) = archived_file("unit.plist")? {
        require_absent(unit_path)?;
        move_file(&source, unit_path)?;
        if let Some(parent) = unit_path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
    }
    for name in [
        "control.json",
        "last-pass.json",
        "last-error.json",
        TICK_STARTED_RECEIPT,
    ] {
        let Some(source) = archived_file(name)? else {
            continue;
        };
        let target = directory.join(name);
        match fs::symlink_metadata(&target) {
            // Written since the archive: newer than the archived copy.
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::rename(&source, &target)?;
            }
            Err(error) => return Err(error),
        }
    }
    fs::File::open(directory)?.sync_all()?;
    // The emptied archive directory goes; one still holding anything stays.
    if let Err(error) = fs::remove_dir(archive)
        && error.kind() != io::ErrorKind::DirectoryNotEmpty
    {
        crate::warn_unrecorded(
            "remove an emptied GC service record archive",
            Err::<(), _>(error),
        );
    }
    crate::phase_telemetry::add("gc_service_record_restored", Duration::ZERO);
    Ok(())
}
