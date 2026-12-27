//! Opening a path without following links, and refusing when that fails.

use super::*;

/// Open `path` as a directory by walking from `/`, every component opened
/// without following a symbolic link: a link anywhere on the path refuses.
pub(super) fn open_path_without_links(path: &Path) -> Result<OwnedFd, Refusal> {
    if !plain_absolute(path) {
        return Err(Refusal::NotARecordedScratch);
    }
    let mut current = open_dir_nofollow(Path::new("/"))
        .map_err(|error| Refusal::Failed(MoveFailure::io(MoveStep::Open, &error)))?;
    for component in path.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        let name = name.to_str().ok_or(Refusal::NotARecordedScratch)?;
        current =
            openat_dir_nofollow(current.as_raw_fd(), name).map_err(|error| open_refusal(&error))?;
    }
    Ok(current)
}

/// Why opening a directory on a recorded path without following links
/// failed: gone (`ENOENT`), not a real directory (a link, `ELOOP`, or not a
/// directory, `ENOTDIR`), or a failed call whose cause is counted (out of
/// descriptors, denied, I/O, ...). Only the first two are judgements about
/// the path; the rest say nothing about it and stop or retry like any
/// failed move.
pub(crate) fn open_refusal(error: &std::io::Error) -> Refusal {
    match error.raw_os_error() {
        Some(libc::ENOENT) => Refusal::Missing,
        Some(libc::ELOOP | libc::ENOTDIR) => Refusal::NotARealDirectory,
        _ => Refusal::Failed(MoveFailure::io(MoveStep::Open, error)),
    }
}

/// Whether the pool holding `record` is not there to judge: its root is
/// missing or not a directory (a volume that is not mounted), or it is on
/// another device than recorded without the broker's scratch container (an
/// empty mount-point directory standing in for the volume). A scratch
/// directory that looks missing then is kept, never forgotten.
///
/// A missing pool root alone does not prove the volume is away: when the
/// nearest ancestor that exists (looked at without following a link) is on
/// the recorded device, the volume is mounted and the pool was really
/// removed, so the record may be forgotten. Any other answer (an ancestor
/// on another device, as the empty mount point of a volume that is not
/// mounted is, or an error other than `ENOENT` on the way up) keeps it.
pub(crate) fn pool_unavailable(record: &ScratchRecord) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match std::fs::symlink_metadata(&record.pool) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let unavailable = !nearest_existing_ancestor_on_device(&record.pool, record.device);
            crate::phase_telemetry::add(
                if unavailable {
                    "session_scratch_pool_absent_volume_away"
                } else {
                    "session_scratch_pool_absent_volume_mounted"
                },
                Duration::ZERO,
            );
            unavailable
        }
        Err(_) => true,
        Ok(metadata) if !metadata.is_dir() => true,
        Ok(metadata) => {
            metadata.dev() != record.device && !record.pool.join(SCRATCH_CONTAINER).is_dir()
        }
    }
}

/// Whether the nearest ancestor of `path` that exists is on `device`:
/// ancestors are looked at without following a link (a link's own device
/// is its parent's), climbing only past `ENOENT`. False on any other error
/// or when no ancestor answers.
fn nearest_existing_ancestor_on_device(path: &Path, device: u64) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    for ancestor in path.ancestors().skip(1) {
        match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) => return metadata.is_dir() && metadata.dev() == device,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    false
}
