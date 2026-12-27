//! Archiving records and pruning old archives.

use super::*;

/// Move a dead record's files (its unit when present, then its plan and
/// receipts) into `archive/<ms>/` inside the service directory, keeping the
/// newest [`RECORD_ARCHIVES_KEPT`] archives. Moves only; nothing of the
/// record is deleted here. The caller holds the directory's installer claim.
///
/// The unit goes first: a crash part-way leaves a plan without its unit,
/// which `status`, `install` and `uninstall` already treat as a stale record,
/// rather than a unit without its plan.
pub(super) fn archive_record(record: &InstallationRecord) -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt as _;
    let _span = crate::phase_telemetry::span("gc_service_record_archive");
    let archives = record.directory.join(RECORD_ARCHIVE_DIRECTORY);
    match fs::DirBuilder::new().mode(0o700).create(&archives) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if !fs::symlink_metadata(&archives)?.is_dir() {
        return Err(invalid("GC service archive path is not a directory"));
    }
    if record.unit_present && !fs::symlink_metadata(&record.unit_path)?.is_file() {
        return Err(invalid("GC service unit path is not a file"));
    }
    let mut stamp = now_unix_ms()?;
    let target = loop {
        let candidate = archives.join(stamp.to_string());
        match fs::DirBuilder::new().mode(0o700).create(&candidate) {
            Ok(()) => break candidate,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => stamp += 1,
            Err(error) => return Err(error),
        }
    };
    if record.unit_present {
        move_file(&record.unit_path, &target.join("unit.plist"))?;
        if let Some(parent) = record.unit_path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
    }
    for name in [
        "plan.json",
        "control.json",
        "last-pass.json",
        "last-error.json",
        TICK_STARTED_RECEIPT,
    ] {
        let source = record.directory.join(name);
        match fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.is_file() => {
                fs::rename(&source, target.join(name))?;
            }
            Ok(_) => return Err(invalid("GC service record holds a non-file path")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    fs::File::open(&target)?.sync_all()?;
    fs::File::open(&record.directory)?.sync_all()?;
    prune_archives(&archives);
    crate::phase_telemetry::add("gc_service_record_archived", Duration::ZERO);
    Ok(target)
}

/// Keep the newest [`RECORD_ARCHIVES_KEPT`] archives; only numeric names are
/// archives, anything else is left alone.
pub(super) fn prune_archives(archives: &Path) {
    let Ok(entries) = fs::read_dir(archives) else {
        return;
    };
    let mut kept: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let stamp = entry.file_name().to_str()?.parse::<u64>().ok()?;
            Some((stamp, entry.path()))
        })
        .collect();
    kept.sort_by_key(|(stamp, _)| std::cmp::Reverse(*stamp));
    for (_, old) in kept.into_iter().skip(RECORD_ARCHIVES_KEPT) {
        crate::warn_unrecorded(
            "prune an old GC service record archive",
            fs::remove_dir_all(old),
        );
    }
}

/// Move one owned file. `LaunchAgents` and the service directory can sit on
/// different volumes, where a rename fails with `EXDEV`: then copy, sync and
/// only then remove the source.
pub(super) fn move_file(source: &Path, destination: &Path) -> io::Result<()> {
    move_file_with(source, destination, |from, to| fs::rename(from, to))
}

pub(super) fn move_file_with(
    source: &Path,
    destination: &Path,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    match rename(source, destination) {
        Ok(()) => return Ok(()),
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {}
        Err(error) => return Err(error),
    }
    let mut from = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(source)?;
    if !from.metadata()?.is_file() {
        return Err(invalid("GC service record holds a non-file path"));
    }
    let mut to = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)?;
    io::copy(&mut from, &mut to)?;
    to.sync_all()?;
    if let Some(parent) = destination.parent() {
        fs::File::open(parent)?.sync_all()?;
    }
    fs::remove_file(source)
}
