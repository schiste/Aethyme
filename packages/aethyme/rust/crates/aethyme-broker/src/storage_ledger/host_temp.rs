//! Host temp folders: how big the per-user temp folder and `/tmp` are, and
//! whether the volume holding them is short of space.
//!
//! Aethyme points the temp variables of every command it runs for a session
//! at the session scratch ([`crate::command_temp`]), but agents and scripts
//! also write to `/tmp` by name, which no variable redirects. Nothing records
//! who made those entries, so they are reported, never deleted: these are not
//! Aethyme's roots.
//!
//! Only the storage worker measures them, after its pass and at most every
//! [`REFRESH_EVERY`]: a one-level listing (at most [`ENTRY_LIMIT`] entries)
//! and a walk of each entry with one deadline for the whole reading
//! ([`MEASURE_BUDGET`]), checked every [`CHECK_EVERY`] children, with at most
//! [`PENDING_LIMIT`] queued directories, never following a symbolic link nor
//! leaving the root's device. Only this user's entries are walked; the
//! broker's own alias directory is left out. Sizes persist per entry (keyed
//! by a salted hash of its name, so no name is stored), unmeasured entries
//! first and then the oldest measured, so a large folder converges over a
//! few passes. `broker status` reads only the small reading file.

use super::{Budgets, GIB, HOUR, check::human, now_ms, write_atomically};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod advice;
mod entry_walk;
mod measure;
mod readings;
mod refresh;
mod roots;
mod sizes;

pub use advice::advice;
use entry_walk::{Beat, EntryWalk, Listed, walk_entry};
use measure::measure_root;
pub use readings::{Reading, RootReading, Sample, TempKind, TempRoot};
pub use refresh::refresh;
#[cfg(test)]
use refresh::refresh_as;
pub use roots::default_roots;
use roots::{name_key, salt};
use sizes::{EntrySize, Sizes, duration_ms};

/// `<host state>/storage-ledger-host-temp/`: the reading and the size cache.
pub const HOST_TEMP_DIRECTORY: &str = "storage-ledger-host-temp";

/// What `broker status` and `storage status` read.
const READING_FILE: &str = "reading.json";

/// Per-entry sizes the next reading resumes from (worker only).
const SIZES_FILE: &str = "sizes.json";

/// The per-host salt of the entry keys (worker only, mode 0600).
const SALT_FILE: &str = "salt";

/// Wall time one reading may spend walking, across all roots.
pub const MEASURE_BUDGET: Duration = Duration::from_secs(10);

/// A reading younger than this is not taken again.
pub const REFRESH_EVERY: Duration = Duration::from_secs(10 * 60);

/// Top-level entries listed per root, at most.
pub const ENTRY_LIMIT: usize = 100_000;

/// Directories queued in one entry's walk, at most.
pub const PENDING_LIMIT: usize = 4_096;

/// Children read between deadline and heartbeat checks.
const CHECK_EVERY: usize = 256;

/// A reading older than this advises nothing (the worker has not run).
const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// One trend sample per root per hour, three days of them.
const SAMPLE_EVERY: Duration = HOUR;

const SAMPLES_PER_ROOT: usize = 72;

/// A volume short of space is advised only when the temp folder on it holds
/// at least this much: below it, the folder is not where the space went.
const SHORT_VOLUME_MIN_BYTES: u64 = GIB;

#[cfg(test)]
mod tests {
    use super::*;

    fn root(path: &Path) -> TempRoot {
        TempRoot {
            kind: TempKind::SystemTmp,
            path: path.to_path_buf(),
        }
    }

    fn reading(bytes: u64, entries: u64, free: u64) -> Reading {
        Reading {
            updated_at_ms: now_ms(),
            roots: vec![RootReading {
                kind: TempKind::SystemTmp,
                path: PathBuf::from("/tmp"),
                entries,
                entries_capped: false,
                other_users_entries: 0,
                aethyme_entries_excluded: 0,
                bytes,
                unmeasured_entries: 0,
                partial: false,
                free_bytes: Some(free),
                total_bytes: None,
                walked_entries: entries,
                measure_ms: 1,
            }],
            history: Vec::new(),
        }
    }

    /// The advice appears above each threshold and not below, says the
    /// entries are not Aethyme's to delete, and names the session scratch.
    #[test]
    fn advice_appears_above_the_thresholds_and_not_below() {
        let budgets = Budgets::default();
        let plenty = budgets.host_temp_free_floor_bytes * 4;
        let now = now_ms();
        let below = reading(budgets.host_temp_advice_bytes - 1, 10, plenty);
        assert!(advice(&below, &budgets, now).is_none());
        let large = reading(budgets.host_temp_advice_bytes, 10, plenty);
        let row = advice(&large, &budgets, now).expect("large bytes advise");
        assert_eq!(row.id, "storage.host-temp-large");
        assert!(matches!(row.severity, crate::StatusAdviceSeverity::Notice));
        assert!(row.reason.contains("never deletes"), "{}", row.reason);
        assert!(row.reason.contains("AETHYME_SESSION_SCRATCH_DIR"));
        assert!(
            row.evidence[0].starts_with("/tmp holds"),
            "{:?}",
            row.evidence
        );
        let many = reading(1, budgets.host_temp_advice_entries, plenty);
        assert!(
            advice(&many, &budgets, now).is_some(),
            "many entries advise"
        );
        // Short of space: a warning, but only when the folder is sizeable.
        let short = reading(
            SHORT_VOLUME_MIN_BYTES,
            10,
            budgets.host_temp_free_floor_bytes - 1,
        );
        let row = advice(&short, &budgets, now).expect("short volume advises");
        assert!(matches!(row.severity, crate::StatusAdviceSeverity::Warning));
        let tiny = reading(SHORT_VOLUME_MIN_BYTES - 1, 10, 1);
        assert!(advice(&tiny, &budgets, now).is_none());
        // Configured thresholds win; a stale reading advises nothing.
        let raised = Budgets {
            host_temp_advice_bytes: u64::MAX,
            ..Budgets::default()
        };
        assert!(advice(&large, &raised, now).is_none());
        let mut stale = large.clone();
        stale.updated_at_ms = now - duration_ms(STALE_AFTER) - 1;
        assert!(advice(&stale, &budgets, now).is_none());
    }

    /// A reading counts and sizes the entries, persists them, and resumes:
    /// the second reading walks only what changed order, never deletes.
    #[test]
    fn reading_counts_entries_and_bytes_and_deletes_nothing() {
        let host = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        for index in 0..5 {
            fs::write(temp.path().join(format!("log-{index}")), vec![1u8; 8192]).unwrap();
        }
        fs::create_dir_all(temp.path().join("checkout/src")).unwrap();
        fs::write(temp.path().join("checkout/src/a"), vec![1u8; 65536]).unwrap();
        let roots = [root(temp.path())];
        let reading = refresh(
            host.path(),
            &roots,
            Duration::from_secs(30),
            true,
            &mut || true,
        )
        .unwrap();
        let measured = &reading.roots[0];
        assert_eq!(measured.entries, 6);
        assert!(!measured.partial, "{measured:?}");
        assert!(measured.bytes >= 5 * 8192 + 65536, "{measured:?}");
        assert_eq!(Reading::load(host.path()), reading);
        assert_eq!(
            fs::read_dir(temp.path()).unwrap().count(),
            6,
            "nothing deleted"
        );
        // Within the refresh interval the stored reading is returned as is.
        fs::write(temp.path().join("late"), b"x").unwrap();
        let again = refresh(
            host.path(),
            &roots,
            Duration::from_secs(30),
            false,
            &mut || true,
        )
        .unwrap();
        assert_eq!(again, reading);
        // A missing root is skipped, not an error.
        let gone = refresh(
            host.path(),
            &[root(&temp.path().join("missing"))],
            Duration::from_secs(1),
            true,
            &mut || true,
        )
        .unwrap();
        assert!(gone.roots.is_empty());
    }

    /// The deadline bounds a reading: an exhausted budget walks nothing,
    /// reports the entries unmeasured and the reading partial, and the next
    /// reading with time left resumes and completes it.
    #[test]
    fn reading_is_bounded_by_its_deadline() {
        let host = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        for index in 0..50 {
            let directory = temp.path().join(format!("store-{index}"));
            fs::create_dir_all(&directory).unwrap();
            for file in 0..20 {
                fs::write(directory.join(format!("f{file}")), b"data").unwrap();
            }
        }
        let roots = [root(temp.path())];
        let started = Instant::now();
        let cut = refresh(host.path(), &roots, Duration::ZERO, true, &mut || true).unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        let measured = &cut.roots[0];
        assert_eq!(measured.entries, 50, "listing is counted regardless");
        assert_eq!(measured.walked_entries, 0, "{measured:?}");
        assert_eq!(measured.unmeasured_entries, 50);
        assert!(measured.partial);
        let full = refresh(
            host.path(),
            &roots,
            Duration::from_secs(30),
            true,
            &mut || true,
        )
        .unwrap();
        assert!(!full.roots[0].partial, "{:?}", full.roots[0]);
        assert_eq!(full.roots[0].unmeasured_entries, 0);
    }

    /// Advice reads only: no file under the host state changes.
    #[test]
    fn status_advice_does_not_write() {
        let host = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("big"), vec![1u8; 4096]).unwrap();
        refresh(
            host.path(),
            &[root(temp.path())],
            Duration::from_secs(5),
            true,
            &mut || true,
        )
        .unwrap();
        fs::write(
            host.path().join(super::super::BUDGET_FILE),
            "[budget]\nhost_temp_advice_bytes = 1\n",
        )
        .unwrap();
        let snapshot = |path: &Path| -> Vec<(PathBuf, u64, std::time::SystemTime)> {
            let mut pending = vec![path.to_path_buf()];
            let mut seen = Vec::new();
            while let Some(next) = pending.pop() {
                let metadata = fs::symlink_metadata(&next).unwrap();
                if metadata.is_dir() {
                    pending.extend(fs::read_dir(&next).unwrap().flatten().map(|e| e.path()));
                }
                seen.push((next, metadata.len(), metadata.modified().unwrap()));
            }
            seen.sort();
            seen
        };
        let before = snapshot(host.path());
        let advice = super::super::cli::status_advice(host.path());
        assert!(
            advice.iter().any(|row| row.id == "storage.host-temp-large"),
            "{advice:?}"
        );
        let status = super::super::cli::status_value(host.path());
        assert_eq!(status["host_temp"]["roots"][0]["entries"], 1);
        assert_eq!(
            snapshot(host.path()),
            before,
            "status wrote under host state"
        );
    }

    fn always() -> impl FnMut() -> bool {
        || true
    }

    fn uid() -> u32 {
        // SAFETY: `geteuid` has no preconditions.
        unsafe { libc::geteuid() }
    }

    /// One huge directory cannot hold the walk past its deadline: a zero
    /// budget stops it at the first check, and a directory with more
    /// subdirectories than the queue cap is measured in part, not queued
    /// in full.
    #[test]
    fn one_huge_directory_is_bounded_by_the_deadline_and_the_queue_cap() {
        use std::os::unix::fs::MetadataExt as _;
        let temp = tempfile::tempdir().unwrap();
        let huge = temp.path().join("huge");
        for index in 0..PENDING_LIMIT + 8 {
            fs::create_dir_all(huge.join(format!("d{index}"))).unwrap();
        }
        let metadata = fs::symlink_metadata(&huge).unwrap();
        let mut beat_fn = always();
        let mut beat = Beat {
            beat: &mut beat_fn,
            last: None,
            lost: false,
        };
        let started = Instant::now();
        let cut = walk_entry(&huge, 0, metadata.dev(), Instant::now(), &mut beat);
        assert!(!cut.complete, "{cut:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
        let deadline = Instant::now() + Duration::from_secs(60);
        let capped = walk_entry(&huge, 0, metadata.dev(), deadline, &mut beat);
        assert!(
            !capped.complete,
            "over the queue cap is partial: {capped:?}"
        );
        // Under the cap the same walk completes.
        let small = temp.path().join("small");
        for index in 0..8 {
            fs::create_dir_all(small.join(format!("d{index}"))).unwrap();
        }
        let done = walk_entry(&small, 0, metadata.dev(), deadline, &mut beat);
        assert!(done.complete, "{done:?}");
    }

    /// Another user's entries are counted, never sized; the broker's alias
    /// directory is left out; the keys are salted per host (0600 salt).
    #[test]
    fn only_this_users_entries_are_sized_and_keys_are_salted() {
        use std::os::unix::fs::PermissionsExt as _;
        let host = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("mine"), vec![1u8; 4096]).unwrap();
        fs::create_dir_all(temp.path().join(format!("ae{}", uid()))).unwrap();
        let roots = [root(temp.path())];
        let mine = refresh_as(
            host.path(),
            &roots,
            Duration::from_secs(5),
            true,
            &mut always(),
            uid(),
        )
        .unwrap();
        assert_eq!(mine.roots[0].entries, 1, "{:?}", mine.roots[0]);
        assert_eq!(mine.roots[0].aethyme_entries_excluded, 1);
        assert_eq!(mine.roots[0].other_users_entries, 0);
        let other = refresh_as(
            host.path(),
            &roots,
            Duration::from_secs(5),
            true,
            &mut always(),
            uid().wrapping_add(1),
        )
        .unwrap();
        assert_eq!(other.roots[0].entries, 0, "{:?}", other.roots[0]);
        assert_eq!(other.roots[0].other_users_entries, 2);
        assert_eq!(other.roots[0].bytes, 0);
        let salt_path = host.path().join(HOST_TEMP_DIRECTORY).join(SALT_FILE);
        let mode = fs::metadata(&salt_path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let salt = fs::read(&salt_path).unwrap();
        assert_ne!(
            name_key(&salt, std::ffi::OsStr::new("mine")),
            name_key(&[], std::ffi::OsStr::new("mine"))
        );
    }

    /// A lost worker lock stops the reading and writes nothing; a reading
    /// stamped in the future does not block the next one.
    #[test]
    fn a_lost_lock_stops_the_reading_and_a_future_stamp_does_not_block() {
        let host = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a"), b"x").unwrap();
        let roots = [root(temp.path())];
        let lost = refresh(
            host.path(),
            &roots,
            Duration::from_secs(5),
            true,
            &mut || false,
        )
        .unwrap();
        assert_eq!(lost, Reading::default());
        assert!(
            !host
                .path()
                .join(HOST_TEMP_DIRECTORY)
                .join(READING_FILE)
                .exists()
        );
        let directory = host.path().join(HOST_TEMP_DIRECTORY);
        let future = Reading {
            updated_at_ms: now_ms() + duration_ms(HOUR),
            ..Reading::default()
        };
        fs::write(
            directory.join(READING_FILE),
            serde_json::to_vec(&future).unwrap(),
        )
        .unwrap();
        let fresh = refresh(
            host.path(),
            &roots,
            Duration::from_secs(5),
            false,
            &mut always(),
        )
        .unwrap();
        assert_eq!(fresh.roots.len(), 1, "a future stamp was taken as fresh");
        assert!(advice(&future, &Budgets::default(), now_ms()).is_none());
    }
}
