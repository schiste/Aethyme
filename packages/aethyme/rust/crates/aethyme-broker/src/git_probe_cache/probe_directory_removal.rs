//! Removing the probe directories a dead process left.

use super::*;

/// Prefix of every probe directory, so leftovers can be recognised.
pub(crate) const PROBE_DIRECTORY_PREFIX: &str = "aethyme-git-probe-";

/// A probe directory older than this cannot belong to a running probe: the
/// probe takes well under a second, and Git commands it runs time out long
/// before an hour.
pub(crate) const STALE_PROBE_DIRECTORY_AGE: Duration = Duration::from_secs(60 * 60);

/// At most this many leftovers are removed per sweep.
pub(crate) const MAX_PROBE_DIRECTORIES_PER_SWEEP: usize = 200;

/// At most this many temporary-directory entries are examined per sweep.
const MAX_TEMP_ENTRIES_EXAMINED: usize = 50_000;

/// What one sweep of the temporary directory did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ProbeDirectorySweep {
    /// `aethyme-git-probe-*` directories removed.
    pub removed: usize,
    /// Legacy `.tmp*` probe directories removed (recognised by exact shape).
    pub legacy_removed: usize,
    /// Matching directories whose removal failed.
    pub failed: usize,
    /// Whether the sweep stopped at a bound with entries left unexamined.
    pub truncated: bool,
}

/// Remove probe directories that a killed process left in the system
/// temporary directory. Bounded, best effort, and never touches a directory
/// whose shape is not exactly a probe's. Only this process's temporary
/// directory (`$TMPDIR`) is swept: probes run under another `TMPDIR` leave
/// their leftovers until a worker with that `TMPDIR` runs.
pub(crate) fn sweep_stale_probe_directories() -> ProbeDirectorySweep {
    let started = std::time::Instant::now();
    let sweep = sweep_probe_directories_in(
        &std::env::temp_dir(),
        SystemTime::now(),
        STALE_PROBE_DIRECTORY_AGE,
        MAX_PROBE_DIRECTORIES_PER_SWEEP,
    );
    crate::phase_telemetry::add("git_probe_dirs_sweep", started.elapsed());
    for _ in 0..sweep.removed + sweep.legacy_removed {
        crate::phase_telemetry::add("git_probe_dirs_removed", Duration::ZERO);
    }
    sweep
}

#[cfg(unix)]
pub(crate) fn sweep_probe_directories_in(
    temp: &Path,
    now: SystemTime,
    min_age: Duration,
    max_removals: usize,
) -> ProbeDirectorySweep {
    let mut sweep = ProbeDirectorySweep::default();
    let Ok(entries) = std::fs::read_dir(temp) else {
        return sweep;
    };
    for (examined, entry) in entries.flatten().enumerate() {
        if examined >= MAX_TEMP_ENTRIES_EXAMINED
            || sweep.removed + sweep.legacy_removed + sweep.failed >= max_removals
        {
            sweep.truncated = true;
            break;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let legacy = if name.starts_with(PROBE_DIRECTORY_PREFIX) {
            false
        } else if name.starts_with(".tmp") {
            true
        } else {
            continue;
        };
        let path = entry.path();
        if !is_stale_probe_directory(&path, legacy, now, min_age) {
            continue;
        }
        // The shared pinned, no-follow tree removal: paced by the unattended
        // pacer the worker installs, and refused unless Git is freshly proven.
        match crate::gc::remove_condemned_tree(&path, None, None) {
            Ok(crate::gc::TreeRemoval::Complete) if legacy => sweep.legacy_removed += 1,
            Ok(crate::gc::TreeRemoval::Complete) => sweep.removed += 1,
            Ok(_) | Err(_) => sweep.failed += 1,
        }
    }
    sweep
}

#[cfg(not(unix))]
pub(crate) fn sweep_probe_directories_in(
    _temp: &Path,
    _now: SystemTime,
    _min_age: Duration,
    _max_removals: usize,
) -> ProbeDirectorySweep {
    ProbeDirectorySweep::default()
}
