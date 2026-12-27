//! Whether foreground work is running on a device.

use super::*;

/// Whether foreground work runs on any of `devices`. With no host state
/// directory nothing can be known and the answer is `false`.
pub(crate) fn active_on(devices: &[u64]) -> bool {
    marker_directory().is_some_and(|directory| {
        active_on_in(&directory, devices, SystemTime::now(), process_matches)
    })
}

/// Whether `process` is still the process that wrote its marker: alive, and
/// started when the marker says (a reused pid names another process).
pub(crate) fn process_matches(process: MarkerProcess) -> bool {
    process_alive(process.pid)
        && (process.start == 0 || process_start(process.pid) == Some(process.start))
}

/// [`active_on`] for `directory` at `now`, with the process check injected.
/// Every entry read is judged, and a dead, reused or expired marker removed,
/// before the answer is given.
pub(crate) fn active_on_in(
    directory: &Path,
    devices: &[u64],
    now: SystemTime,
    matches: impl Fn(MarkerProcess) -> bool,
) -> bool {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return false;
    };
    let mut active = false;
    for (scanned, entry) in entries.flatten().enumerate() {
        if scanned >= MAX_SCANNED_MARKERS {
            return true;
        }
        let name = entry.file_name();
        let Some((device, process)) = name.to_str().and_then(parse_marker_name) else {
            continue;
        };
        let expired = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > MAX_MARKER_AGE);
        if expired || !matches(process) {
            std::fs::remove_file(entry.path()).ok();
            continue;
        }
        active |= devices.contains(&device);
    }
    active
}

pub(super) fn marker_directory() -> Option<PathBuf> {
    #[cfg(test)]
    {
        // Tests never write into the real host state directory.
        tests::DIRECTORY_OVERRIDE.with(|directory| directory.borrow().clone())
    }
    #[cfg(not(test))]
    {
        crate::host_state::default_host_state_dir().map(|directory| directory.join(DIRECTORY))
    }
}
