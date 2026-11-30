//! Prune orphan gate logs older than 24 h from `<repo>/.aethyme/logs/gates/`.
//!
//! Every gate run writes a log there; a failed run renames it to
//! `<name>.fail-<ms>.log` and the row records that renamed path. The reviewed
//! `gc plan` removes the log of a `gate_results` row once the row ages out
//! (`gate_results_days`), so a log some row names is `gc plan`'s to remove, or
//! the aged-row lane's (`gate_row_expiry`), which runs right after this one.
//! A log no row names never had a row to age out (a run that never recorded
//! one, an interrupted run, or a row removed by an earlier plan whose file
//! removal was interrupted), and nothing else listed the directory. On the
//! busiest repository 2,331 files older than 24 h (1.4 GB) sat there, 147 of
//! them (116 MB) named by no row.
//!
//! The detached worker runs this lane once an hour at most: a regular file in
//! the gate log directory whose modification time is more than 24 h old is
//! unlinked unless ANY `gate_results` row names its file name. A cache hit
//! returns the old row's `log_path` and writes no new row, so a cached
//! failure's log must stay as long as its row does. Symbolic links,
//! directories and other entry types are never touched, and the directory is
//! re-checked (device and inode) before every unlink. Unlinks go through the
//! unattended deletion pacer and a deadline, and a pass examines and removes a
//! bounded number of files.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// Broker meta key: when the last complete pass finished (epoch ms).
pub(crate) const LAST_PASS_KEY: &str = "gate_logs.last_pass_ms";
/// A log is kept until it is older than this.
pub(crate) const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// A complete pass is not repeated sooner than this.
pub(crate) const PASS_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Directory entries one pass examines at most.
pub(crate) const EXAMINE_CAP: usize = 5_000;
/// Files one pass removes at most.
pub(crate) const REMOVE_CAP: usize = 500;
/// One pass stops starting unlinks after this long.
pub(crate) const PASS_BUDGET: Duration = Duration::from_secs(10);

const GATE_LOG_DIR: &str = ".aethyme/logs/gates";

/// What bounds one pass.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) examine: usize,
    pub(crate) remove: usize,
    pub(crate) budget: Duration,
}

impl Limits {
    pub(crate) const DEFAULT: Limits = Limits {
        examine: EXAMINE_CAP,
        remove: REMOVE_CAP,
        budget: PASS_BUDGET,
    };
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct GateLogPass {
    pub(crate) examined: u64,
    pub(crate) removed: u64,
    pub(crate) kept_referenced: u64,
    pub(crate) bytes_removed: u64,
    /// The directory did not resolve to a real directory inside the repository.
    pub(crate) dir_unresolved: u64,
    /// The directory could not be listed.
    pub(crate) read_dir_failed: u64,
    /// An unlink failed.
    pub(crate) remove_failed: u64,
    /// The directory was no longer the one the pass started in.
    pub(crate) dir_changed: u64,
    /// The pacer refused an unlink (memory pressure, busy deleter slot).
    pub(crate) paced_stop: u64,
    /// A cap, the deadline, the pacer or a changed directory ended the pass
    /// before the listing did; the next run continues.
    pub(crate) capped: bool,
}

/// The file names (never paths) that gate result rows name.
pub(crate) type ReferencedLogs = HashSet<OsString>;

/// The unlink gate of one pass: `before` asks permission (false stops the
/// pass), `after` reports one removal and its bytes.
pub(crate) struct Pacing<'a> {
    pub(crate) before: &'a mut dyn FnMut(Option<Instant>) -> bool,
    pub(crate) after: &'a mut dyn FnMut(u64),
}

#[cfg(unix)]
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|metadata| (metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn identity(path: &Path) -> Option<(u64, u64)> {
    std::fs::metadata(path).ok().map(|_| (0, 0))
}

/// The gate log directory as one pass resolved it: a real directory inside
/// the repository, with the device and inode it had then. The orphan lane and
/// the aged-row expiry lane both unlink only through this.
pub(crate) struct GateDir {
    resolved: std::path::PathBuf,
    captured: (u64, u64),
}

/// What a row's log path is, judged against the directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LogState {
    /// No such file: nothing to unlink.
    Missing,
    /// A regular file directly inside the gate log directory (byte length).
    Safe(u64),
    /// A link, a non-regular entry, a file outside the directory, or a path
    /// that cannot be inspected: never unlinked.
    Unsafe(&'static str),
}

impl GateDir {
    /// `None` unless `.aethyme/logs/gates` resolves, through every ancestor,
    /// to a directory inside the repository root: a link anywhere on the way
    /// would let an unlink leave it.
    pub(crate) fn resolve(main_root: &Path) -> Option<GateDir> {
        let _span = crate::phase_telemetry::span("gate_log_retention_resolve");
        let resolved = match (
            std::fs::canonicalize(main_root.join(GATE_LOG_DIR)),
            std::fs::canonicalize(main_root),
        ) {
            (Ok(resolved), Ok(root)) if resolved == root.join(GATE_LOG_DIR) => resolved,
            _ => return None,
        };
        let captured = identity(&resolved)?;
        Some(GateDir { resolved, captured })
    }

    /// Still the directory the pass resolved: a swap since then (a link put
    /// in place of an ancestor, the directory replaced) is not.
    pub(crate) fn unchanged(&self) -> bool {
        identity(&self.resolved) == Some(self.captured)
    }

    /// Judge the log `path` a row names, without following a link.
    pub(crate) fn inspect(&self, path: &Path) -> LogState {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return LogState::Missing,
            Err(_) => return LogState::Unsafe("cannot inspect"),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return LogState::Unsafe("not a regular file");
        }
        let inside = path
            .parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok())
            .is_some_and(|parent| parent == self.resolved);
        if !inside {
            return LogState::Unsafe("outside the gate log directory");
        }
        LogState::Safe(metadata.len())
    }

    /// Unlink the regular file `name` directly inside the directory. The
    /// caller has asked the pacer; the directory is re-checked first.
    pub(crate) fn unlink(&self, name: &std::ffi::OsStr) -> Result<(), std::io::Error> {
        if !self.unchanged() {
            return Err(std::io::Error::other("gate log directory changed"));
        }
        std::fs::remove_file(self.resolved.join(name))
    }
}

/// Remove the gate logs under `main_root` older than `max_age` at `now` that
/// no row in `referenced` names. Never follows a symbolic link and never
/// leaves the directory it resolved at the start.
pub(crate) fn prune(
    main_root: &Path,
    referenced: &ReferencedLogs,
    now: SystemTime,
    max_age: Duration,
    limits: Limits,
    pacing: Pacing<'_>,
) -> GateLogPass {
    let mut pass = GateLogPass::default();
    let deadline = Instant::now() + limits.budget;
    let Some(dir) = GateDir::resolve(main_root) else {
        pass.dir_unresolved += 1;
        return pass;
    };
    let resolved = dir.resolved.clone();
    let entries = {
        let _span = crate::phase_telemetry::span("gate_log_retention_open_dir");
        std::fs::read_dir(&resolved)
    };
    let Ok(entries) = entries else {
        pass.read_dir_failed += 1;
        return pass;
    };
    let Pacing { before, after } = pacing;
    let mut unlink_time = Duration::ZERO;
    for entry in entries {
        if pass.examined as usize >= limits.examine
            || pass.removed as usize >= limits.remove
            || Instant::now() >= deadline
        {
            pass.capped = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        pass.examined += 1;
        // `DirEntry::file_type` does not follow a link.
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        // A modification time in the future is not old.
        if !now.duration_since(modified).is_ok_and(|age| age > max_age) {
            continue;
        }
        if referenced.contains(&entry.file_name()) {
            pass.kept_referenced += 1;
            continue;
        }
        if !before(Some(deadline)) {
            pass.paced_stop += 1;
            pass.capped = true;
            break;
        }
        // Still the directory the pass resolved: a swap since then (a link
        // put in place of an ancestor, the directory replaced) ends the pass.
        if !dir.unchanged() {
            pass.dir_changed += 1;
            pass.capped = true;
            break;
        }
        let started = Instant::now();
        let removed = std::fs::remove_file(entry.path());
        unlink_time += started.elapsed();
        match removed {
            Ok(()) => {
                pass.removed += 1;
                pass.bytes_removed += metadata.len();
                after(metadata.len());
            }
            Err(_) => pass.remove_failed += 1,
        }
    }
    crate::phase_telemetry::add("gate_log_retention_unlink", unlink_time);
    pass
}

/// Whether a complete pass at `last_pass_ms` leaves the next one not due.
pub(crate) fn not_due(last_pass_ms: Option<i64>, now_ms: i64) -> bool {
    last_pass_ms.is_some_and(|last| {
        now_ms.saturating_sub(last) >= 0 && (now_ms - last) < PASS_INTERVAL.as_millis() as i64
    })
}

impl crate::Broker {
    /// One bounded pass of the gate log lane. Cheap when not due: one meta
    /// read and no directory listing.
    pub(crate) fn run_gate_log_retention_lane(&self) -> Option<GateLogPass> {
        self.run_gate_log_retention_lane_with(Limits::DEFAULT)
    }

    pub(crate) fn run_gate_log_retention_lane_with(&self, limits: Limits) -> Option<GateLogPass> {
        let now_ms = crate::clock::epoch_ms();
        let last = self
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok());
        if not_due(last, now_ms) {
            crate::phase_telemetry::add("gate_log_retention_skipped_not_due", Duration::ZERO);
            return None;
        }
        let _span = crate::phase_telemetry::span("gate_log_retention");
        let referenced = {
            let _span = crate::phase_telemetry::span("gate_log_retention_referenced");
            match self.referenced_gate_logs() {
                Ok(referenced) => referenced,
                Err(error) => {
                    // Unknown references keep every log.
                    crate::phase_telemetry::add(
                        "gate_log_retention_references_unreadable",
                        Duration::ZERO,
                    );
                    crate::warn_unrecorded("read gate log references", Err::<(), _>(error));
                    return None;
                }
            }
        };
        let pass = {
            let _span = crate::phase_telemetry::span("gate_log_retention_prune");
            prune(
                self.main_root(),
                &referenced,
                SystemTime::now(),
                MAX_AGE,
                limits,
                Pacing {
                    before: &mut crate::gc::unattended_pacing::before_unattended_unlink,
                    after: &mut crate::gc::unattended_pacing::after_unattended_unlink,
                },
            )
        };
        for (name, count) in [
            ("gate_log_retention_dir_unresolved", pass.dir_unresolved),
            ("gate_log_retention_read_dir_failed", pass.read_dir_failed),
            ("gate_log_retention_remove_failed", pass.remove_failed),
            ("gate_log_retention_dir_changed", pass.dir_changed),
            ("gate_log_retention_paced_stop", pass.paced_stop),
        ] {
            for _ in 0..count.min(1_000) {
                crate::phase_telemetry::add(name, Duration::ZERO);
            }
        }
        crate::phase_telemetry::attach(
            "gate_log_retention",
            serde_json::to_value(&pass).unwrap_or_default(),
        );
        if !pass.capped {
            crate::warn_unrecorded(
                "record the gate log pass",
                self.store_ref()
                    .meta_set(LAST_PASS_KEY, &now_ms.to_string())
                    .map_err(|error| error.to_string()),
            );
        }
        Some(pass)
    }

    /// The file names every `gate_results` row names, whatever its age or
    /// session: those logs are `gc plan`'s to remove with their rows.
    fn referenced_gate_logs(&self) -> Result<ReferencedLogs, String> {
        let conn = self.store_ref().connection();
        let mut statement = conn
            .prepare("SELECT log_path FROM gate_results WHERE log_path IS NOT NULL")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        let mut names = ReferencedLogs::new();
        for path in rows {
            let path = path.map_err(|error| error.to_string())?;
            if let Some(name) = Path::new(&path).file_name() {
                names.insert(name.to_os_string());
            }
        }
        Ok(names)
    }
}

#[cfg(test)]
pub(crate) mod tests;
