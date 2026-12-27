//! Per-session scratch directories: a place the broker owns, creates and
//! removes, where a session's build output and temporary files go instead of
//! the system temp folder.
//!
//! Layout: `<pool>/.aethyme-session-scratch/s<session>-<hex ms>`, where
//! `<pool>` is the broker-owned worktree pool directory that holds the
//! session's checkout. That puts the directory
//!
//! - on the same volume as the checkout (and as the pool's checkout trash,
//!   so removal is one O(1) rename into the trash, never a copy);
//! - outside every checkout, so it never shows up in `git status`;
//! - under a dot-named container, which pool scanners skip like the trash
//!   (`is_worktree_root_infrastructure`).
//!
//! Removal is a deletion path and is written like one. Only a directory the
//! broker created and recorded (pool, entry name, device and inode) is ever
//! moved, and only after [`verify`] proves, through descriptors opened
//! without following links from `/` down: every component of the recorded
//! path is a real directory, the container is a private directory owned by
//! this user carrying the broker's marker, the entry still has the recorded
//! identity, and nothing crosses a device. The move is a rename into the
//! pool's checkout trash ([`crate::checkout_trash`]); the host-wide paced
//! deleter unlinks it later, after its own open-file observation. Nothing
//! here unlinks anything.
//!
//! Commands the broker runs for a session get the path as
//! [`SESSION_SCRATCH_ENV`]. `TMPDIR` (and `TMP`, `TEMP`) are not pointed at
//! the scratch directory itself: a pool path on the busiest machine is 87
//! bytes and holds a space, so a scratch path is about 130 bytes, past the
//! Unix socket path limit (104 bytes on macOS, 108 on Linux) before any
//! socket name is added. Each command instead gets its own run directory
//! inside it, handed out through a short alias when its path is too long
//! ([`crate::command_temp`]).

use crate::checkout_trash::{
    c_name, checked, fstat, fstatat_nofollow, is_directory, open_dir_nofollow, openat_dir_nofollow,
};
use std::collections::BTreeMap;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod command_scratch;
mod container_checks;
mod creation;
mod entry_names;
mod failure_scope;
mod finished_listing;
mod finished_run_removal;
mod finished_runs;
mod finished_signals;
mod markers;
mod move_failures;
mod open_checks;
mod ownership_checks;
mod records;
mod refusals;
mod rename;
mod signal_removal;
mod trash_removal;

pub(crate) use command_scratch::measure;
pub(crate) use command_scratch::remember_for_commands;
pub(crate) use command_scratch::remembered_for_commands;
pub(crate) use container_checks::container_has_entries;
pub(crate) use container_checks::container_holds_only_scratch;
#[cfg(test)]
pub(crate) use container_checks::unrecorded_entries;
pub(crate) use container_checks::unrecorded_in;
pub(crate) use creation::create;
use creation::open_container;
use entry_names::entry_name;
pub(crate) use entry_names::is_entry_name;
pub(crate) use entry_names::is_entry_name_for;
use entry_names::plain_absolute;
pub(crate) use failure_scope::FailureScope;
pub(crate) use finished_listing::RunsHint;
pub(crate) use finished_listing::finished_runs_after;
pub(crate) use finished_listing::finished_runs_hint;
use finished_listing::finished_signal_entry;
pub(crate) use finished_run_removal::move_finished_run_to_trash;
use finished_run_removal::remove_container_if_empty;
pub(crate) use finished_runs::FinishedRun;
pub(crate) use finished_runs::finished_runs;
use finished_runs::open_run_container;
use finished_runs::read_marker;
pub(crate) use finished_signals::ContainerListing;
pub(crate) use finished_signals::list_container;
use finished_signals::read_container;
pub(crate) use finished_signals::signal_finished_run;
use markers::marker_matches;
use markers::private_directory;
use markers::write_marker;
pub(crate) use move_failures::MoveFailure;
pub(crate) use move_failures::MoveStep;
use open_checks::open_path_without_links;
pub(crate) use open_checks::open_refusal;
pub(crate) use open_checks::pool_unavailable;
pub(crate) use ownership_checks::reidentify;
pub(crate) use ownership_checks::verify;
pub(crate) use records::ScratchRecord;
pub(crate) use records::ScratchRecords;
pub(crate) use refusals::Refusal;
use rename::exclusive_rename;
#[cfg(test)]
pub(crate) use rename::fail_renames_for_test;
#[cfg(test)]
pub(crate) use rename::fail_renames_of_for_test;
pub(crate) use signal_removal::clear_finished_signals;
pub(crate) use signal_removal::forget_finished_run;
use signal_removal::unlink_signal;
use trash_removal::STORE_FAILURE;
pub(crate) use trash_removal::TrashedScratch;
pub(crate) use trash_removal::move_to_trash;
use trash_removal::open_trash_for_move;

/// The container directory inside a worktree pool.
pub(crate) const SCRATCH_CONTAINER: &str = ".aethyme-session-scratch";

/// Marker file proving the container is the broker's.
pub(crate) const SCRATCH_MARKER: &str = ".aethyme-scratch-marker";

const SCRATCH_MARKER_CONTENT: &str = "aethyme session scratch v1\n";

/// Prefix of a finished-run signal, `<container>/.aethyme-finished.<entry>`:
/// an empty file written after a finished-run marker of the scratch
/// directory `<entry>` ([`signal_finished_run`]), so the retirement pass
/// lists only the done containers that changed. Broker bookkeeping, like the
/// marker: never content of the container.
const FINISHED_SIGNAL_PREFIX: &str = ".aethyme-finished.";

/// The variable commands the broker runs for a session receive.
pub const SESSION_SCRATCH_ENV: &str = "AETHYME_SESSION_SCRATCH_DIR";

/// Longest accepted entry name (`s<i64>-<hex ms>-<n>` fits easily).
const ENTRY_NAME_MAX: usize = 64;

/// Attempts at a fresh name when one is taken.
const CREATE_ATTEMPTS: u32 = 8;

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> (tempfile::TempDir, PathBuf) {
        let owner = tempfile::tempdir().unwrap();
        let pool = std::fs::canonicalize(owner.path()).unwrap().join("pool");
        std::fs::create_dir_all(&pool).unwrap();
        (owner, pool)
    }

    #[test]
    fn entry_names_are_bound_to_their_session() {
        assert!(is_entry_name_for("s12-19a2b3c4d5e", 12));
        assert!(is_entry_name_for("s12-19a2b3c4d5e-3", 12));
        assert!(!is_entry_name_for("s12-19a2b3c4d5e", 13));
        assert!(!is_entry_name_for("s12-", 12));
        assert!(!is_entry_name_for("s12-XYZ", 12));
        assert!(!is_entry_name_for("s12-1a/..", 12));
        assert!(!is_entry_name_for("s12-1a-2-3", 12));
        assert!(is_entry_name("s7-ff"));
        assert!(!is_entry_name(".aethyme-scratch-marker"));
    }

    /// A missing pool is unavailable only when its nearest existing
    /// ancestor is on another device than recorded (a volume that is not
    /// mounted leaves its mount point on the parent volume); on the
    /// recorded device the volume is mounted and the pool is really gone.
    #[test]
    fn a_missing_pool_is_unavailable_only_off_the_recorded_device() {
        use std::os::unix::fs::MetadataExt as _;
        let (_owner, pool) = pool();
        let mut record = create(&pool, 5).unwrap();
        let device = std::fs::metadata(&pool).unwrap().dev();
        assert_eq!(record.device, device);
        assert!(!pool_unavailable(&record), "a present pool is available");

        std::fs::remove_dir_all(&pool).unwrap();
        assert!(
            !pool_unavailable(&record),
            "removed from a mounted volume: really gone"
        );
        record.pool = pool.join("deeper").join("still");
        assert!(
            !pool_unavailable(&record),
            "the nearest existing ancestor decides, however far up"
        );

        record.device = device.wrapping_add(1000);
        assert!(
            pool_unavailable(&record),
            "an ancestor on another volume: the recorded one is away"
        );
    }

    #[test]
    fn a_created_directory_is_private_marked_and_verifies() {
        let (_owner, pool) = pool();
        let record = create(&pool, 4).unwrap();
        let path = record.path();
        assert!(path.is_dir());
        assert!(path.starts_with(pool.join(SCRATCH_CONTAINER)));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
        assert!(pool.join(SCRATCH_CONTAINER).join(SCRATCH_MARKER).is_file());
        assert!(verify(&record).is_ok());
        let second = create(&pool, 4).unwrap();
        assert_ne!(
            second.entry, record.entry,
            "a fresh one never reuses a name"
        );
    }

    #[test]
    fn a_path_that_is_not_the_recorded_scratch_is_refused() {
        let (_owner, pool) = pool();
        let record = create(&pool, 9).unwrap();
        // Another session's name.
        let mut other = record.clone();
        other.session_id = 10;
        assert_eq!(verify(&other).err(), Some(Refusal::NotARecordedScratch));
        // A path escaping the container.
        let mut escape = record.clone();
        escape.entry = "../elsewhere".into();
        assert_eq!(verify(&escape).err(), Some(Refusal::NotARecordedScratch));
        // A relative pool.
        let mut relative = record.clone();
        relative.pool = PathBuf::from("pool");
        assert_eq!(verify(&relative).err(), Some(Refusal::NotARecordedScratch));
        // Same name, another directory.
        // (made before the original goes, so it never reuses its inode).
        let replacement = pool.join("replacement");
        std::fs::create_dir(&replacement).unwrap();
        std::fs::remove_dir(record.path()).unwrap();
        std::fs::rename(&replacement, record.path()).unwrap();
        assert_eq!(verify(&record).err(), Some(Refusal::IdentityChanged));
        // A symlink in place of the entry.
        let target = pool.join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::remove_dir(record.path()).unwrap();
        std::os::unix::fs::symlink(&target, record.path()).unwrap();
        assert_eq!(verify(&record).err(), Some(Refusal::NotARealDirectory));
        let mut moved = |_: &Path,
                         _: &str,
                         _: crate::checkout_trash::TrashRow|
         -> Result<(), String> { Ok(()) };
        assert!(move_to_trash(&record, &mut moved).is_err());
        assert!(target.is_dir(), "a link's target is never moved");
    }

    #[test]
    fn a_link_above_the_pool_or_a_foreign_container_is_refused() {
        let (owner, pool) = pool();
        let record = create(&pool, 3).unwrap();
        let alias = std::fs::canonicalize(owner.path()).unwrap().join("alias");
        std::os::unix::fs::symlink(&pool, &alias).unwrap();
        let mut through_link = record.clone();
        through_link.pool = alias;
        assert_eq!(
            verify(&through_link).err(),
            Some(Refusal::NotARealDirectory)
        );
        std::fs::remove_file(pool.join(SCRATCH_CONTAINER).join(SCRATCH_MARKER)).unwrap();
        assert_eq!(verify(&record).err(), Some(Refusal::ForeignContainer));
    }

    #[test]
    fn a_verified_directory_moves_into_the_trash_without_unlinking() {
        let (_owner, pool) = pool();
        let record = create(&pool, 5).unwrap();
        std::fs::write(record.path().join("build.o"), b"output").unwrap();
        let mut recorded = Vec::new();
        let mut record_pending =
            |dir: &Path, entry: &str, row: crate::checkout_trash::TrashRow| -> Result<(), String> {
                recorded.push((dir.to_path_buf(), entry.to_string(), row));
                Ok(())
            };
        let moved = move_to_trash(&record, &mut record_pending).unwrap();
        assert!(!record.path().exists());
        assert!(moved.trash_dir.join(&moved.entry).join("build.o").is_file());
        assert!(moved.row.scratch && moved.row.stripped && !moved.row.pending);
        assert_eq!(recorded.len(), 1);
        assert!(recorded[0].2.pending, "recorded pending before the rename");
        assert!(crate::checkout_trash::is_broker_entry_name(&moved.entry));
        assert_eq!(verify(&record).err(), Some(Refusal::Missing));
    }

    /// A remount renumbers the device: the record is re-identified by its
    /// marked container, its session-bound name and its inode, and only
    /// then; another directory under the same name is still refused.
    #[test]
    fn a_remounted_directory_is_reidentified_by_marker_name_and_inode() {
        let (_owner, pool) = pool();
        let record = create(&pool, 11).unwrap();
        let mut remounted = record.clone();
        remounted.device = remounted.device.wrapping_add(1000);
        assert_eq!(verify(&remounted).err(), Some(Refusal::IdentityChanged));
        let updated = reidentify(&remounted).unwrap();
        assert_eq!(updated.device, record.device);
        assert_eq!(updated.inode, record.inode);
        assert!(verify(&updated).is_ok());
        // Same device: no remount, nothing to re-identify.
        assert_eq!(reidentify(&record).err(), Some(Refusal::IdentityChanged));
        // A remount and a swapped directory: refused.
        let replacement = pool.join("replacement");
        std::fs::create_dir(&replacement).unwrap();
        std::fs::remove_dir(record.path()).unwrap();
        std::fs::rename(&replacement, record.path()).unwrap();
        assert_eq!(reidentify(&remounted).err(), Some(Refusal::IdentityChanged));
        // A remount with the marker gone: refused.
        let fresh = create(&pool, 12).unwrap();
        let mut fresh_remounted = fresh.clone();
        fresh_remounted.device = fresh_remounted.device.wrapping_add(1000);
        std::fs::remove_file(pool.join(SCRATCH_CONTAINER).join(SCRATCH_MARKER)).unwrap();
        assert_eq!(
            reidentify(&fresh_remounted).err(),
            Some(Refusal::ForeignContainer)
        );
    }

    /// A container of scratch directories is broker state (a root holding
    /// it is still empty of content); anything else in it is not.
    #[test]
    fn a_container_of_scratch_directories_is_broker_state() {
        let (_owner, pool) = pool();
        let record = create(&pool, 8).unwrap();
        let container = pool.join(SCRATCH_CONTAINER);
        assert!(container_holds_only_scratch(&container));
        assert!(container_has_entries(&container));
        std::fs::remove_dir(record.path()).unwrap();
        assert!(container_holds_only_scratch(&container));
        assert!(
            !container_has_entries(&container),
            "only the marker is left"
        );
        std::fs::write(container.join("notes.txt"), b"mine").unwrap();
        assert!(!container_holds_only_scratch(&container));
    }

    /// A finished run is found by its marker and moved into the trash; a
    /// run swapped for a symbolic link before the move is not followed.
    #[test]
    fn a_finished_run_moves_and_a_swapped_link_is_not_followed() {
        let (_owner, pool) = pool();
        let record = create(&pool, 21).unwrap();
        let bases = [PathBuf::from("/tmp")];
        let mut record_pending =
            |_: &Path, _: &str, _: crate::checkout_trash::TrashRow| Ok::<(), String>(());
        let temp =
            crate::command_temp::CommandTemp::create_in(&record.path(), &bases, false).unwrap();
        std::fs::write(temp.run_dir().join("left.tmp"), b"x").unwrap();
        drop(temp);
        let runs = finished_runs(&record, 10);
        assert_eq!(runs.len(), 1, "{runs:?}");
        let moved = move_finished_run_to_trash(&record, &runs[0], &mut record_pending).unwrap();
        assert!(
            moved
                .trash_dir
                .join(&moved.entry)
                .join("left.tmp")
                .is_file()
        );
        assert!(moved.row.scratch && moved.row.stripped);
        forget_finished_run(&record, &runs[0]);
        assert!(finished_runs(&record, 10).is_empty());

        let temp =
            crate::command_temp::CommandTemp::create_in(&record.path(), &bases, false).unwrap();
        let run = temp.run_dir();
        std::fs::write(run.join("left.tmp"), b"x").unwrap();
        drop(temp);
        let runs = finished_runs(&record, 10);
        assert_eq!(runs.len(), 1);
        let target = pool.join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep.txt"), b"not the broker's").unwrap();
        std::fs::remove_file(run.join("left.tmp")).unwrap();
        std::fs::remove_dir(&run).unwrap();
        std::os::unix::fs::symlink(&target, &run).unwrap();
        assert_eq!(
            move_finished_run_to_trash(&record, &runs[0], &mut record_pending).err(),
            Some(Refusal::NotARealDirectory)
        );
        assert!(
            target.join("keep.txt").is_file(),
            "a link is never followed"
        );
        assert!(
            std::fs::symlink_metadata(&run)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn unrecorded_entries_are_listed_not_touched() {
        let (_owner, pool) = pool();
        let record = create(&pool, 6).unwrap();
        std::fs::create_dir(pool.join(SCRATCH_CONTAINER).join("someone-else")).unwrap();
        let recorded = std::collections::BTreeSet::from([record.entry.clone()]);
        assert_eq!(
            unrecorded_entries(&pool, &recorded, 10),
            vec!["someone-else".to_string()]
        );
        assert!(pool.join(SCRATCH_CONTAINER).join("someone-else").is_dir());
    }

    /// Finishing a non-empty run signals its scratch directory beside it in
    /// the container. A signal is broker bookkeeping: never an unrecorded
    /// entry, never content that keeps a root or a container, cleared only
    /// through the verified container, and gone with the last directory.
    #[test]
    fn a_finished_run_signal_is_broker_bookkeeping() {
        let (_owner, pool) = pool();
        let record = create(&pool, 31).unwrap();
        let container = pool.join(SCRATCH_CONTAINER);
        let temp = crate::command_temp::CommandTemp::create_in(
            &record.path(),
            &[PathBuf::from("/tmp")],
            false,
        )
        .unwrap();
        std::fs::write(temp.run_dir().join("left.tmp"), b"x").unwrap();
        drop(temp);
        let listing = list_container(&pool);
        assert_eq!(listing.signals, vec![record.entry.clone()]);
        assert_eq!(listing.entries, vec![record.entry.clone()]);
        let recorded = std::collections::BTreeSet::from([record.entry.clone()]);
        assert!(unrecorded_entries(&pool, &recorded, 10).is_empty());
        assert!(container_holds_only_scratch(&container));

        // Not a scratch directory inside a container: nothing to signal.
        assert_eq!(signal_finished_run(&pool), None);
        // A signal whose directory is gone is no content of the container.
        let orphan = format!("{FINISHED_SIGNAL_PREFIX}s32-abc");
        std::fs::write(container.join(&orphan), b"").unwrap();
        assert_eq!(list_container(&pool).signals.len(), 2);
        assert_eq!(
            clear_finished_signals(&pool, &[record.entry.clone(), "s32-abc".into()]),
            2
        );
        assert!(list_container(&pool).signals.is_empty());

        assert_eq!(signal_finished_run(&record.path()), Some(true));
        std::fs::write(container.join(&orphan), b"").unwrap();
        let mut record_pending =
            |_: &Path, _: &str, _: crate::checkout_trash::TrashRow| Ok::<(), String>(());
        // Only signals and the marker are left once the directory moved:
        // the emptied container goes as before.
        let runs = finished_runs(&record, 10);
        forget_finished_run(&record, &runs[0]);
        move_to_trash(&record, &mut record_pending).unwrap();
        assert!(!container.exists(), "the emptied container is removed");
    }

    /// The listing hint: no container or an empty one says no runs, a
    /// marker name says runs, a container that cannot be read says nothing.
    #[test]
    fn the_finished_runs_hint_tells_unreadable_from_empty() {
        let (_owner, pool) = pool();
        let record = create(&pool, 41).unwrap();
        let done = record.path().join(crate::command_temp::DONE_CONTAINER);
        assert_eq!(finished_runs_hint(&record), RunsHint::NoRuns);
        std::fs::write(&done, b"").unwrap();
        assert_eq!(finished_runs_hint(&record), RunsHint::Unknown);
        std::fs::remove_file(&done).unwrap();
        std::fs::create_dir(&done).unwrap();
        assert_eq!(finished_runs_hint(&record), RunsHint::NoRuns);
        std::fs::write(done.join("r1-2-3"), b"{}").unwrap();
        assert_eq!(finished_runs_hint(&record), RunsHint::Runs);
    }

    /// Clearing signals never removes a directory named like one, never
    /// follows a link named like one to its target, and never touches a
    /// name that is not a signal.
    #[test]
    fn clearing_signals_touches_nothing_else() {
        let (_owner, pool) = pool();
        let _record = create(&pool, 42).unwrap();
        let container = pool.join(SCRATCH_CONTAINER);
        let directory = container.join(format!("{FINISHED_SIGNAL_PREFIX}s43-abc"));
        std::fs::create_dir(&directory).unwrap();
        let target = pool.join("target.txt");
        std::fs::write(&target, b"not a signal").unwrap();
        let link = container.join(format!("{FINISHED_SIGNAL_PREFIX}s44-abc"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let other = container.join("notes.txt");
        std::fs::write(&other, b"mine").unwrap();

        clear_finished_signals(
            &pool,
            &["s43-abc".into(), "s44-abc".into(), "notes.txt".into()],
        );

        assert!(directory.is_dir(), "a directory is never unlinked");
        assert!(target.is_file(), "a link's target is never touched");
        assert!(other.is_file(), "a non-signal is never touched");
    }
}
