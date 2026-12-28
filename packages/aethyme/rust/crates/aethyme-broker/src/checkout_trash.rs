//! Retired checkouts: renamed into a broker trash directory inside their
//! worktree pool, then deleted later by one host-wide, self-paced deleter.
//!
//! Removing a checkout used to mean `git worktree remove`, which unlinks the
//! whole tree (often hundreds of thousands of build outputs) inside the
//! caller's deadline and under the repository lifecycle claim. Here the
//! caller does two O(1) steps instead: `renameat(2)` the checkout into the
//! pool's trash (same parent directory, so the same volume) and drop its Git
//! registration. The branch ref is never touched. The deleter later unlinks
//! the tree at a steady rate that slows under load but never below a floor,
//! rises to a bounded catch-up rate while the trash is behind
//! ([`TrashBacklog::behind`]), and runs unpaced below the disk headroom.
//!
//! Scope is narrow on purpose:
//!
//! - Only a checkout under a broker-owned pool root (proved by the broker's
//!   own records, by the caller) is moved; everything else is removed by Git
//!   as before.
//! - The trash is [`TRASH_DIR`], created fresh with mode 0700 and a marker
//!   file; an existing one that is a symlink, not a directory, not owned by
//!   this user, open to others, or without the marker is refused. Every step
//!   works relative to directory descriptors opened without following links.
//! - The registration is looked up from the repository side and must name
//!   exactly this checkout; a worktree locked by anyone but the broker is
//!   refused.
//! - The deleter deletes only entries that match the broker's name format
//!   and that the broker recorded at rename time with their device and inode,
//!   re-checked on the pinned directory before deletion. Anything else in the
//!   trash is left alone and counted (`checkout_trash_unrecognized`). The tree
//!   removal never follows a symlink and never crosses a mount point.
//!
//! Only a caller that has already established that every byte of the
//! checkout is in Git, in a verified recovery archive, or catalogued
//! regenerable output may move it here.

pub(crate) use atomic_rename::rename_noreplace;
pub(crate) use backlog::TrashBacklog;
pub(crate) use dir_handles::fstat;
pub(crate) use dir_handles::fstatat_nofollow;
pub(crate) use dir_handles::open_dir_nofollow;
pub(crate) use dir_handles::openat_dir_nofollow;
pub(crate) use drain_pacer::DrainPacer;
use empty_trash_removal::remove_trash_if_empty;
pub(crate) use entry_name_checks::is_broker_entry_name;
pub(crate) use entry_name_checks::is_broker_entry_name_for;
pub(crate) use entry_name_checks::registration_of;
pub(crate) use entry_state_checks::TrashEntryState;
pub(crate) use entry_state_checks::entry_created_ms;
pub(crate) use entry_state_checks::stale_unconfirmable;
pub(crate) use entry_state_checks::trash_entry_state;
pub(crate) use environment_removal::BestEffortEnvironmentsScope;
use environment_removal::destroy_environments;
pub(crate) use identity_checks::IdentityMismatch;
pub(crate) use identity_checks::TrashRow;
use identity_checks::creator_gone;
pub(crate) use identity_checks::identity_mismatch;
pub(crate) use identity_checks::this_process_identity;
use lane_holder::CATCHUP_LANE_REPOSITORY_PREFIX;
pub(crate) use lane_holder::CatchupLaneProbe;
#[cfg(test)]
pub(crate) use lane_holder::catchup_lane_holder;
pub(crate) use lane_holder::probe_catchup_lane_lock;
use lane_lock::LANE_LOCK_REOPEN_ATTEMPTS;
use lane_lock::is_per_repository_lane_lock_name;
use lane_lock::run_after_lane_lock_hook;
pub(crate) use lane_lock::try_catchup_lane_lock;
#[cfg(test)]
pub(crate) use lane_lock_removal::LaneLockReap;
pub(crate) use lane_lock_removal::reap_idle_lane_locks;
pub(crate) use limits::DELETER_CATCHUP_LOADED_UNLINKS_PER_SECOND;
pub(crate) use limits::DELETER_CATCHUP_UNLINKS_PER_SECOND;
pub(crate) use limits::DELETER_FLOOR_UNLINKS_PER_SECOND;
pub(crate) use limits::DELETER_LOCK_FILE;
use limits::DELETER_PACE_RESAMPLE_EVERY;
pub(crate) use limits::DELETER_STEADY_UNLINKS_PER_SECOND;
pub(crate) use limits::STALE_PENDING_AFTER_MS;
pub(crate) use limits::TRASH_BACKLOG_AGE_MS;
pub(crate) use limits::TRASH_BACKLOG_ENTRIES;
pub(crate) use limits::TRASH_CATCHUP_MAX;
pub(crate) use limits::TRASH_DIR;
pub(crate) use limits::TRASH_FAILURE_REPORT_AFTER;
use limits::TRASH_LOCATION_CHECK_EVERY;
use limits::TRASH_MARKER;
use limits::TRASH_MARKER_CONTENT;
pub(crate) use lock_checks::foreign_worktree_lock;
pub(crate) use locks::CatchupLaneLock;
pub(crate) use locks::try_deleter_lock;
pub(crate) use names::TrashRows;
pub(crate) use names::TrashedCheckout;
pub(crate) use names::c_name;
use names::c_path;
pub(crate) use names::checked;
pub(crate) use open_checks::open_trash;
pub(crate) use open_checks::open_trash_classified;
pub(crate) use open_errors::TrashOpenError;
pub(crate) use open_errors::errno_cause;
pub(crate) use pace_types::DeleterPace;
pub(crate) use pace_types::DrainNeed;
pub(crate) use pace_types::HostPressure;
pub(crate) use pressure::sample_host_pressure;
use rate_share::RateShare;
#[cfg(test)]
use rate_window::DELETER_MAX_RATE_DEBT;
#[cfg(test)]
use rate_window::DELETER_MIN_SLEEP;
use rate_window::RateWindow;
pub(crate) use rebind_checks::apply_rebind;
pub(crate) use rebind_checks::rebind_rows;
pub(crate) use rebind_refusal::RebindRefusal;
pub(crate) use rebind_tally::RebindTally;
use std::collections::BTreeMap;
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
pub(crate) use strip_failures::StripMoveFailure;
pub(crate) use strip_move_removal::move_directory_to_trash;
pub(crate) use strip_types::StripMoveRefusal;
pub(crate) use strip_types::StripMoveStep;
pub(crate) use strip_types::StrippedDirectory;
pub(crate) use trash_dir::TrashDir;
pub(crate) use trash_dir::is_directory;
pub(crate) use trash_dir::new_entry_name;
use unlink_limiter::UnlinkLimiter;
use worktree_move_removal::TrashMove;
pub(crate) use worktree_move_removal::move_orphan_worktree_to_trash;
pub(crate) use worktree_move_removal::move_verification_worktree_to_trash;
pub(crate) use worktree_move_removal::move_worktree_to_trash;
use worktree_move_steps_removal::move_worktree_to_trash_as;

mod atomic_rename;
mod backlog;
mod deleter_pace;
mod deletion_flags;
mod dir_handles;
mod drain_counters;
mod drain_entry_removal;
mod drain_pacer;
mod drain_pacer_controls;
mod drain_pacer_rates;
mod drain_removal;
mod drain_report;
mod drain_rows;
mod empty_trash_removal;
mod entry_name_checks;
mod entry_state_checks;
mod environment_removal;
mod identity_checks;
mod lane_holder;
mod lane_lock;
mod lane_lock_removal;
mod limits;
mod lock_checks;
mod locks;
mod names;
mod open_checks;
mod open_errors;
mod pace_types;
mod parallel_removal;
mod pressure;
mod rate_share;
mod rate_window;
mod rebind_checks;
mod rebind_refusal;
mod rebind_tally;
mod strip_failures;
mod strip_move_removal;
mod strip_types;
mod trash_dir;
mod unlink_limiter;
mod worktree_move_removal;
mod worktree_move_steps_removal;

#[cfg(target_os = "macos")]
use deletion_flags::clear_deletion_flags;
#[cfg(not(target_os = "macos"))]
use deletion_flags::clear_deletion_flags;
pub(crate) use drain_counters::drain_time_this_process;
pub(crate) use drain_counters::mark_priority_raised;
use drain_counters::volume_available_bytes;
use drain_entry_removal::DrainContext;
#[cfg(test)]
pub(crate) use drain_entry_removal::drain_trash;
pub(crate) use drain_entry_removal::drain_trash_paced;
use drain_removal::drain_trash_in;
pub(crate) use drain_report::TrashDrainReport;
use drain_rows::DELETER_PROCESS_USE_BUDGET;
pub(crate) use drain_rows::TRASH_IN_USE_NAMES_MAX;
pub(crate) use drain_rows::apply_drain_rows;
use drain_rows::drain_order;
pub(crate) use drain_rows::rows_awaiting_deletion;
pub(crate) use parallel_removal::TRASH_CATCHUP_THREADS;
pub(crate) use parallel_removal::drain_trash_parallel;
#[cfg(test)]
use parallel_removal::partition_rows;
pub(crate) use parallel_removal::trash_volumes_available;

static TRASH_NONCE: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    /// Test seam: environment destruction fails.
    pub(crate) static FAIL_ENVIRONMENT_DESTROY: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

thread_local! {
    /// Set by a retirement past its deadline: a failed environment
    /// destruction no longer keeps the checkout (see
    /// [`BestEffortEnvironmentsScope`]).
    static ENVIRONMENTS_BEST_EFFORT: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// Test hook run between taking the lock and checking the path, where
    /// the reaper's unlink can land.
    static AFTER_LANE_LOCK_HOOK: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

/// This process raised its own disk I/O priority (the worker's trash
/// catch-up lane process): its below-headroom drains are held to the
/// catch-up rate instead of running unpaced.
static PRIORITY_RAISED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Wall time this process has spent in [`drain_trash_paced`], for the
/// drain's share of a worker run.
static DRAIN_NANOS_THIS_PROCESS: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A repository with one commit and two linked checkouts in a pool.
    struct Fixture {
        _dir: tempfile::TempDir,
        main: PathBuf,
        pool: PathBuf,
        repo: crate::git::GitRepo,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let main = dir.path().join("main");
            std::fs::create_dir_all(&main).unwrap();
            git(&main, &["init", "-q", "-b", "main"]);
            std::fs::write(main.join("base.txt"), "base\n").unwrap();
            git(&main, &["add", "base.txt"]);
            git(&main, &["commit", "-qm", "base"]);
            let pool = dir.path().join("pool");
            std::fs::create_dir_all(&pool).unwrap();
            let repo = crate::git::GitRepo::discover(&main).unwrap();
            Self {
                _dir: dir,
                main,
                pool,
                repo,
            }
        }

        fn checkout(&self, name: &str) -> PathBuf {
            let path = self.pool.join(name);
            git(
                &self.main,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    &format!("branch-{name}"),
                    path.to_str().unwrap(),
                ],
            );
            path
        }

        fn common(&self) -> PathBuf {
            self.main.join(".git")
        }

        fn trash(&self, checkout: &Path, session_id: i64) -> Result<TrashedCheckout, String> {
            move_worktree_to_trash(
                &self.repo,
                &self.common(),
                &self.pool,
                checkout,
                session_id,
                &mut |_, _, _| Ok(()),
            )
        }
    }

    fn rows_of(trashed: &TrashedCheckout) -> TrashRows {
        let mut rows = TrashRows::new();
        rows.entry(trashed.trash_dir.clone())
            .or_default()
            .insert(trashed.entry.clone(), trashed.row);
        rows
    }

    /// Retiring renames the checkout into the pool's private, marked trash
    /// before anything is unlinked: every file is still there, Git no longer
    /// lists the worktree, the branch is untouched.
    #[test]
    fn a_checkout_is_renamed_into_the_trash_before_any_unlink() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("one");
        std::fs::create_dir_all(checkout.join("target/debug")).unwrap();
        std::fs::write(checkout.join("target/debug/artifact"), "built\n").unwrap();

        let trashed = fixture.trash(&checkout, 7).unwrap();

        assert!(!checkout.exists(), "the checkout path is free at once");
        assert_eq!(trashed.trash_dir, fixture.pool.join(TRASH_DIR));
        assert!(is_broker_entry_name(&trashed.entry));
        assert_eq!(
            std::fs::read_to_string(trashed.path().join("target/debug/artifact")).unwrap(),
            "built\n",
            "nothing was unlinked by the move"
        );
        assert!(trashed.registration_removed);
        let listing = std::process::Command::new("git")
            .args(["worktree", "list", "--porcelain"])
            .current_dir(&fixture.main)
            .output()
            .unwrap();
        let listing = String::from_utf8_lossy(&listing.stdout).into_owned();
        assert!(!listing.contains("pool/one"), "{listing}");
        let branch = std::process::Command::new("git")
            .args(["rev-parse", "--verify", "refs/heads/branch-one"])
            .current_dir(&fixture.main)
            .output()
            .unwrap();
        assert!(branch.status.success(), "the branch ref is untouched");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(fixture.pool.join(TRASH_DIR))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    /// A worktree locked by its user is refused and left in place.
    #[test]
    fn a_user_locked_worktree_is_refused() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("locked");
        git(
            &fixture.main,
            &[
                "worktree",
                "lock",
                "--reason",
                "mine",
                checkout.to_str().unwrap(),
            ],
        );
        let error = fixture.trash(&checkout, 1).unwrap_err();
        assert!(error.contains("locked"), "{error}");
        assert!(checkout.join("base.txt").exists());
    }

    /// A checkout whose `.git` file points at another worktree's
    /// registration is refused: the registration is looked up from the
    /// repository side, and both must agree.
    #[test]
    fn a_dot_git_pointing_at_another_registration_is_refused() {
        let fixture = Fixture::new();
        let victim = fixture.checkout("victim");
        let forger = fixture.checkout("forger");
        let victim_pointer = std::fs::read_to_string(victim.join(".git")).unwrap();
        std::fs::write(forger.join(".git"), victim_pointer).unwrap();
        let error = fixture.trash(&forger, 1).unwrap_err();
        assert!(!error.is_empty());
        assert!(forger.exists());
        assert!(
            victim.join("base.txt").exists(),
            "the other checkout is untouched"
        );
        let admin = fixture.common().join("worktrees/victim");
        assert!(admin.exists(), "the other registration is untouched");
    }

    /// A directory Git does not list is refused.
    #[test]
    fn an_unregistered_directory_is_refused() {
        let fixture = Fixture::new();
        let stray = fixture.pool.join("stray");
        std::fs::create_dir_all(&stray).unwrap();
        std::fs::write(stray.join(".git"), "gitdir: /nowhere/at/all\n").unwrap();
        assert!(fixture.trash(&stray, 1).is_err());
        assert!(stray.exists());
    }

    /// A checkout outside the pool it is said to belong to is refused.
    #[test]
    fn a_checkout_outside_the_pool_is_refused() {
        let fixture = Fixture::new();
        let elsewhere = fixture._dir.path().join("elsewhere");
        git(
            &fixture.main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "elsewhere",
                elsewhere.to_str().unwrap(),
            ],
        );
        let error = move_worktree_to_trash(
            &fixture.repo,
            &fixture.common(),
            &fixture.pool,
            &elsewhere,
            1,
            &mut |_, _, _| Ok(()),
        )
        .unwrap_err();
        assert!(error.contains("not directly inside"), "{error}");
        assert!(elsewhere.join("base.txt").exists());
    }

    /// A pre-existing directory of the trash's name without the broker's
    /// marker, and a symlink in its place, are both refused.
    #[test]
    fn a_foreign_or_symlinked_trash_is_refused() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("one");
        std::fs::create_dir(fixture.pool.join(TRASH_DIR)).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            fixture.pool.join(TRASH_DIR),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let error = fixture.trash(&checkout, 1).unwrap_err();
        assert!(error.contains("marker"), "{error}");
        assert!(checkout.join("base.txt").exists());

        std::fs::remove_dir(fixture.pool.join(TRASH_DIR)).unwrap();
        let elsewhere = fixture._dir.path().join("somewhere-else");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, fixture.pool.join(TRASH_DIR)).unwrap();
        let error = fixture.trash(&checkout, 1).unwrap_err();
        assert!(error.contains("not a real directory"), "{error}");
        assert!(checkout.join("base.txt").exists());
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    /// Only recorded entries are deleted: a name the broker never recorded,
    /// and one whose identity differs from the record, are left alone and
    /// counted.
    #[test]
    fn unrecorded_entries_are_left_alone() {
        let fixture = Fixture::new();
        let trashed = fixture.trash(&fixture.checkout("one"), 1).unwrap();
        let stranger = trashed.trash_dir.join("0000000000001-9-9-9");
        std::fs::create_dir(&stranger).unwrap();
        std::fs::write(stranger.join("keep.txt"), "not ours\n").unwrap();
        let odd = trashed.trash_dir.join("someone-elses");
        std::fs::create_dir(&odd).unwrap();
        let mut rows = rows_of(&trashed);

        let report = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );

        assert_eq!(report.entries_removed, 1, "{report:?}");
        assert!(!trashed.path().exists());
        assert_eq!(report.unrecognized, 2, "{report:?}");
        assert!(stranger.join("keep.txt").exists());
        assert!(odd.exists());
        assert!(rows.is_empty());
    }

    /// A symlink inside a trashed tree is removed as a link: what it points
    /// at, outside the trash, survives.
    #[test]
    fn a_symlink_inside_a_trashed_tree_is_not_followed() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("one");
        let outside = fixture._dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("precious.txt"), "precious\n").unwrap();
        std::os::unix::fs::symlink(&outside, checkout.join("link")).unwrap();
        let trashed = fixture.trash(&checkout, 1).unwrap();
        let mut rows = rows_of(&trashed);

        let report = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );

        assert_eq!(report.entries_removed, 1, "{report:?}");
        assert_eq!(
            std::fs::read_to_string(outside.join("precious.txt")).unwrap(),
            "precious\n"
        );
    }

    /// A run stopped part-way (its deadline, as a killed run would be)
    /// leaves the entry recorded, and the next run finishes it.
    #[test]
    fn the_deleter_resumes_an_entry_stopped_part_way() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("one");
        std::fs::create_dir_all(checkout.join("a/b")).unwrap();
        for index in 0..50 {
            std::fs::write(checkout.join(format!("a/b/file-{index}")), "x").unwrap();
        }
        let trashed = fixture.trash(&checkout, 1).unwrap();
        let mut rows = rows_of(&trashed);

        let stopped = drain_trash(&mut rows, Instant::now(), DeleterPace::Unpaced);
        assert_eq!(stopped.entries_removed, 0);
        assert!(trashed.path().exists());
        assert_eq!(stopped.entries_pending, 1);
        assert!(stopped.budget_stopped, "the budget stop is reported");

        let resumed = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );
        assert_eq!(resumed.entries_removed, 1, "{resumed:?}");
        assert!(!trashed.path().exists());
        assert_eq!(resumed.entries_pending, 0);
        assert!(!resumed.budget_stopped, "{resumed:?}");
    }

    thread_local! {
        static SCRIPTED_PRESSURE: std::cell::Cell<HostPressure> =
            const { std::cell::Cell::new(HostPressure { loaded: false, memory_warning: false, memory_critical: false }) };
    }

    fn scripted_pressure() -> HostPressure {
        SCRIPTED_PRESSURE.with(std::cell::Cell::get)
    }

    fn set_scripted_pressure(pressure: HostPressure) {
        SCRIPTED_PRESSURE.with(|cell| cell.set(pressure));
    }

    fn row_for_backlog(failures: u32, pending: bool) -> TrashRow {
        TrashRow {
            device: 1,
            inode: 1,
            session_id: 1,
            failures,
            pending,
            creator_pid: 0,
            creator_started_ms: 0,
            stripped: true,
            scratch: false,
            verification: false,
            identity_mismatch: None,
            environments_pending: false,
        }
    }

    /// A drain writes back only what it changed: a confirmation stored by
    /// another process during the drain is not overwritten with the
    /// drain's stale `pending`, a new row survives, a failure the drain
    /// counted and a confirmation it made are applied, and an entry it
    /// removed is dropped.
    #[test]
    fn a_drain_writes_back_only_the_fields_it_changed() {
        let dir = PathBuf::from("/pool").join(TRASH_DIR);
        let name = |nonce: u32| format!("1790000000000-1-1-{nonce}");
        let mut before = TrashRows::new();
        for (nonce, pending) in [(1, true), (2, false), (3, true), (4, false)] {
            before
                .entry(dir.clone())
                .or_default()
                .insert(name(nonce), row_for_backlog(0, pending));
        }
        // The drain: 1 still pending (its creator lives), 2 failed once,
        // 3 confirmed, 4 removed.
        let mut after = before.clone();
        let entries = after.get_mut(&dir).unwrap();
        entries.get_mut(&name(2)).unwrap().failures = 1;
        entries.get_mut(&name(3)).unwrap().pending = false;
        entries.remove(&name(4));
        // Meanwhile another process confirmed 1 and recorded 5.
        let mut current = before.clone();
        let stored = current.get_mut(&dir).unwrap();
        stored.get_mut(&name(1)).unwrap().pending = false;
        stored.insert(name(5), row_for_backlog(0, true));

        apply_drain_rows(&mut current, &before, &after);

        let stored = &current[&dir];
        assert!(
            !stored[&name(1)].pending,
            "the confirmation made meanwhile survives"
        );
        assert_eq!(stored[&name(2)].failures, 1);
        assert!(!stored[&name(3)].pending);
        assert!(!stored.contains_key(&name(4)));
        assert!(
            stored[&name(5)].pending,
            "a row recorded meanwhile survives"
        );
    }

    /// The trash is behind once it holds [`TRASH_BACKLOG_ENTRIES`] entries
    /// or one a day old; unconfirmed rows and entries already reported as
    /// failing do not count.
    #[test]
    fn a_growing_or_old_backlog_puts_the_trash_behind() {
        let now = 1_800_000_000_000_i64;
        let dir = PathBuf::from("/pool").join(TRASH_DIR);
        let name = |created: i64, nonce: usize| format!("{created:013}-1-1-{nonce}");
        let mut rows = TrashRows::new();
        for nonce in 0..TRASH_BACKLOG_ENTRIES - 1 {
            rows.entry(dir.clone())
                .or_default()
                .insert(name(now - 60_000, nonce), row_for_backlog(0, false));
        }
        rows.entry(dir.clone())
            .or_default()
            .insert(name(now - 120_000, 900), row_for_backlog(0, true));
        rows.entry(dir.clone()).or_default().insert(
            name(now - 120_000, 901),
            row_for_backlog(TRASH_FAILURE_REPORT_AFTER, false),
        );
        let small = TrashBacklog::of(&rows);
        assert_eq!(small.entries, TRASH_BACKLOG_ENTRIES - 1, "{small:?}");
        assert_eq!(small.oldest_age_ms(now), Some(60_000));
        assert!(!small.behind(now), "a small, recent backlog stays gentle");

        rows.entry(dir.clone())
            .or_default()
            .insert(name(now - 30_000, 999), row_for_backlog(0, false));
        let grown = TrashBacklog::of(&rows);
        assert_eq!(grown.entries, TRASH_BACKLOG_ENTRIES);
        assert!(grown.behind(now), "growth past the threshold is behind");

        let mut old = TrashRows::new();
        old.entry(dir).or_default().insert(
            name(now - TRASH_BACKLOG_AGE_MS, 0),
            row_for_backlog(0, false),
        );
        let old = TrashBacklog::of(&old);
        assert_eq!(old.oldest_age_ms(now), Some(TRASH_BACKLOG_AGE_MS));
        assert!(old.behind(now), "one entry a day old is behind");
        assert!(!TrashBacklog::default().behind(now));
    }

    /// Behind, the pace rises above the steady rate, held lower under load
    /// or memory warning and to the floor at critical memory pressure, and
    /// never above the catch-up maximum outside disk pressure; with no
    /// backlog it stays the gentle pace.
    #[test]
    fn a_backlog_raises_the_pace_within_its_maximum() {
        let clear = HostPressure::default();
        let loaded = HostPressure {
            loaded: true,
            ..HostPressure::default()
        };
        let warning = HostPressure {
            memory_warning: true,
            ..HostPressure::default()
        };
        let critical = HostPressure {
            memory_critical: true,
            loaded: true,
            ..HostPressure::default()
        };
        assert_eq!(
            DeleterPace::for_need(DrainNeed::Gentle, clear),
            DeleterPace::Steady
        );
        assert_eq!(
            DeleterPace::for_need(DrainNeed::Gentle, loaded),
            DeleterPace::Floor
        );
        assert_eq!(
            DeleterPace::for_need(DrainNeed::Gentle, warning),
            DeleterPace::Steady,
            "the gentle pace ignores memory, as before"
        );
        assert_eq!(
            DeleterPace::for_need(DrainNeed::Backlog, clear),
            DeleterPace::Catchup
        );
        assert_eq!(
            DeleterPace::for_need(DrainNeed::Backlog, loaded),
            DeleterPace::CatchupLoaded
        );
        assert_eq!(
            DeleterPace::for_need(DrainNeed::Backlog, warning),
            DeleterPace::CatchupLoaded
        );
        assert_eq!(
            DeleterPace::for_need(DrainNeed::Backlog, critical),
            DeleterPace::Floor
        );
        assert_eq!(
            DeleterPace::for_need(DrainNeed::DiskPressure, critical),
            DeleterPace::Unpaced
        );
        for pace in [
            DeleterPace::Steady,
            DeleterPace::Floor,
            DeleterPace::CatchupLoaded,
            DeleterPace::Catchup,
        ] {
            let rate = pace.unlinks_per_second().unwrap();
            assert!(rate <= DELETER_CATCHUP_UNLINKS_PER_SECOND, "{pace:?}");
            assert!(rate >= DELETER_FLOOR_UNLINKS_PER_SECOND, "{pace:?}");
        }
        const {
            assert!(DELETER_CATCHUP_LOADED_UNLINKS_PER_SECOND > DELETER_STEADY_UNLINKS_PER_SECOND);
            assert!(DELETER_CATCHUP_UNLINKS_PER_SECOND > DELETER_CATCHUP_LOADED_UNLINKS_PER_SECOND);
        };
        assert_eq!(DrainNeed::of(true, true), DrainNeed::DiskPressure);
        assert_eq!(DrainNeed::of(false, true), DrainNeed::Backlog);
        assert_eq!(DrainNeed::of(false, false), DrainNeed::Gentle);
    }

    /// A catching-up drain reads the host's pressure again and follows it;
    /// a fixed pace never changes.
    #[test]
    fn a_catching_up_pacer_follows_host_pressure() {
        set_scripted_pressure(HostPressure::default());
        let mut pacer = DrainPacer::for_need(DrainNeed::Backlog, scripted_pressure);
        assert_eq!(pacer.pace(), DeleterPace::Catchup);
        set_scripted_pressure(HostPressure {
            loaded: true,
            ..HostPressure::default()
        });
        assert_eq!(pacer.resample(), DeleterPace::CatchupLoaded);
        set_scripted_pressure(HostPressure {
            memory_critical: true,
            ..HostPressure::default()
        });
        assert_eq!(pacer.resample(), DeleterPace::Floor);
        set_scripted_pressure(HostPressure::default());
        assert_eq!(pacer.resample(), DeleterPace::Catchup);
        let mut fixed = DrainPacer::fixed(DeleterPace::Steady);
        assert_eq!(fixed.resample(), DeleterPace::Steady);
        assert_eq!(fixed.need(), None);
    }

    /// A stall inside one entry (the volume blocking unlinks for 10 s) is
    /// not banked: once it ends the limiter lets through at most the bounded
    /// debt before sleeping again, and about the rate over the next second,
    /// instead of the ~80,000 unlinks the stall left undone in one burst.
    #[test]
    fn a_stall_never_buys_an_unpaced_burst() {
        let rate = DELETER_CATCHUP_UNLINKS_PER_SECOND;
        let per_interval =
            |interval: Duration| (f64::from(rate) * interval.as_secs_f64()).ceil() as u64;
        let start = Instant::now();
        let mut now = start;
        let mut window = RateWindow::new(Some(rate), now);
        // A second at the rate (unlinks themselves take no time here).
        while now < start + Duration::from_secs(1) {
            if let Some(sleep) = window.admit(now) {
                now += sleep;
            }
        }
        // The volume stalls for 10 s.
        now += Duration::from_secs(10);
        let stall_end = now;
        let mut burst = 0_u64;
        loop {
            match window.admit(now) {
                None => burst += 1,
                Some(sleep) => {
                    now += sleep;
                    break;
                }
            }
            assert!(burst < 1_000_000, "the limiter never slept again");
        }
        assert!(
            burst <= per_interval(DELETER_MAX_RATE_DEBT) + per_interval(DELETER_MIN_SLEEP) + 8,
            "{burst} unlinks issued without a sleep after the stall"
        );
        let mut next_second = burst + 1;
        while now < stall_end + Duration::from_secs(1) {
            if let Some(sleep) = window.admit(now) {
                now += sleep;
            }
            next_second += 1;
        }
        assert!(
            next_second
                <= per_interval(Duration::from_secs(1))
                    + per_interval(DELETER_MAX_RATE_DEBT)
                    + per_interval(DELETER_MIN_SLEEP)
                    + 8,
            "{next_second} unlinks in the second after the stall"
        );
        // Unpaced never sleeps.
        let mut unpaced = RateWindow::new(None, start);
        assert_eq!(unpaced.admit(start), None);
    }

    /// In a process that raised its disk I/O priority, the below-headroom
    /// mode is held to the catch-up rate (and the configured ceiling)
    /// instead of running unpaced; elsewhere it stays unpaced.
    #[test]
    fn a_raised_process_caps_the_unpaced_mode() {
        set_scripted_pressure(HostPressure::default());
        let raised = DrainPacer::for_need(DrainNeed::DiskPressure, scripted_pressure)
            .with_unpaced_cap(Some(DELETER_CATCHUP_UNLINKS_PER_SECOND));
        assert_eq!(raised.pace(), DeleterPace::Unpaced);
        assert_eq!(
            raised.unlinks_per_second(),
            Some(DELETER_CATCHUP_UNLINKS_PER_SECOND)
        );
        let ceiling = DrainPacer::for_need(DrainNeed::DiskPressure, scripted_pressure)
            .with_unpaced_cap(Some(DELETER_CATCHUP_UNLINKS_PER_SECOND))
            .with_ceiling(Some(500));
        assert_eq!(ceiling.unlinks_per_second(), Some(500));
        let worker =
            DrainPacer::for_need(DrainNeed::DiskPressure, scripted_pressure).with_unpaced_cap(None);
        assert_eq!(worker.unlinks_per_second(), None);
        let paced = DrainPacer::for_need(DrainNeed::Gentle, scripted_pressure)
            .with_unpaced_cap(Some(DELETER_CATCHUP_UNLINKS_PER_SECOND));
        assert_eq!(
            paced.unlinks_per_second(),
            Some(DELETER_STEADY_UNLINKS_PER_SECOND)
        );
    }

    /// An explicitly configured rate holds every paced mode at or below it;
    /// a higher one changes nothing, and below the headroom it stays
    /// unpaced.
    #[test]
    fn a_configured_ceiling_holds_every_paced_mode() {
        set_scripted_pressure(HostPressure::default());
        let capped =
            DrainPacer::for_need(DrainNeed::Backlog, scripted_pressure).with_ceiling(Some(500));
        assert_eq!(capped.pace(), DeleterPace::Catchup);
        assert_eq!(capped.unlinks_per_second(), Some(500));
        assert_eq!(capped.ceiling(), Some(500));
        let gentle =
            DrainPacer::for_need(DrainNeed::Gentle, scripted_pressure).with_ceiling(Some(500));
        assert_eq!(gentle.unlinks_per_second(), Some(500));
        let higher = DrainPacer::for_need(DrainNeed::Backlog, scripted_pressure)
            .with_ceiling(Some(1_000_000));
        assert_eq!(
            higher.unlinks_per_second(),
            Some(DELETER_CATCHUP_UNLINKS_PER_SECOND)
        );
        let unpaced = DrainPacer::for_need(DrainNeed::DiskPressure, scripted_pressure)
            .with_ceiling(Some(500));
        assert_eq!(unpaced.unlinks_per_second(), None);
        let none = DrainPacer::for_need(DrainNeed::Backlog, scripted_pressure).with_ceiling(None);
        assert_eq!(
            none.unlinks_per_second(),
            Some(DELETER_CATCHUP_UNLINKS_PER_SECOND)
        );
    }

    /// An entry the last run passed over as in use, however old, does not
    /// keep the trash behind; the rest of the backlog still counts.
    #[test]
    fn an_entry_in_use_does_not_keep_the_trash_behind() {
        let now = 1_800_000_000_000_i64;
        let dir = PathBuf::from("/pool").join(TRASH_DIR);
        let held = format!("{:013}-1-1-0", now - 2 * TRASH_BACKLOG_AGE_MS);
        let fresh = format!("{:013}-1-1-1", now - 60_000);
        let mut rows = TrashRows::new();
        for name in [&held, &fresh] {
            rows.entry(dir.clone())
                .or_default()
                .insert(name.clone(), row_for_backlog(0, false));
        }
        assert!(TrashBacklog::of(&rows).behind(now), "counted, it is behind");
        let in_use = std::collections::BTreeSet::from([held.clone()]);
        let deletable = TrashBacklog::deletable(&rows, &in_use);
        assert_eq!(deletable.entries, 1, "{deletable:?}");
        assert_eq!(deletable.oldest_age_ms(now), Some(60_000));
        assert!(!deletable.behind(now));
    }

    /// Several deleter threads each take their own entries: every recorded
    /// entry goes, the one a process uses stays (and is retried), an
    /// unrecorded name is counted once and left alone, no symlink is
    /// followed, and each thread paces itself at its share of the rate.
    #[test]
    fn a_parallel_drain_splits_the_entries_and_keeps_every_guard() {
        let fixture = Fixture::new();
        let outside = fixture._dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("precious.txt"), "precious\n").unwrap();
        let mut rows = TrashRows::new();
        let mut trashed = Vec::new();
        for index in 0..5 {
            let checkout = fixture.checkout(&format!("parallel-{index}"));
            std::os::unix::fs::symlink(&outside, checkout.join("link")).unwrap();
            std::fs::create_dir_all(checkout.join("node_modules/dep")).unwrap();
            std::fs::write(checkout.join("node_modules/dep/index.js"), "x").unwrap();
            let moved = fixture.trash(&checkout, index + 1).unwrap();
            rows.entry(moved.trash_dir.clone())
                .or_default()
                .insert(moved.entry.clone(), moved.row);
            trashed.push(moved);
        }
        let stranger = trashed[0].trash_dir.join("0000000000001-9-9-9");
        std::fs::create_dir(&stranger).unwrap();
        let held = std::fs::canonicalize(trashed[2].path()).unwrap();
        let in_use =
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "shell".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: held.clone(),
            }]);
        let parts = partition_rows(&rows, 3);
        assert_eq!(parts.len(), 3);
        assert_eq!(
            parts
                .iter()
                .map(|part| part.values().map(BTreeMap::len).sum::<usize>())
                .sum::<usize>(),
            5,
            "every row in exactly one part"
        );

        // The slice's free-space change is measured once, before the
        // threads start and after they join: here a scripted 1,000 then
        // 5,000 bytes, whatever each thread's per-entry deltas were.
        let readings = std::cell::Cell::new(0_u64);
        let report = drain_trash_parallel(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            || DrainPacer::fixed(DeleterPace::Unpaced),
            3,
            Some(in_use),
            || {
                readings.set(readings.get() + 1);
                Some(if readings.get() == 1 { 1_000 } else { 5_000 })
            },
        );

        assert_eq!(readings.get(), 2, "measured once before and once after");
        assert_eq!(report.bytes, 4_000, "{report:?}");
        assert_eq!(report.stripped_bytes, 0, "{report:?}");
        assert_eq!(report.scratch_bytes, 0, "{report:?}");
        assert_eq!(report.threads, 3);
        assert_eq!(report.entries_removed, 4, "{report:?}");
        assert_eq!(report.entries_in_use, 1, "{report:?}");
        assert_eq!(report.unrecognized, 1, "{report:?}");
        assert_eq!(report.entries_pending, 1, "{report:?}");
        assert!(held.exists());
        assert!(stranger.exists());
        for (index, moved) in trashed.iter().enumerate() {
            assert_eq!(moved.path().exists(), index == 2, "{index}");
        }
        assert_eq!(
            std::fs::read_to_string(outside.join("precious.txt")).unwrap(),
            "precious\n"
        );
        let left = rows
            .values()
            .flat_map(|entries| entries.keys())
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(left, vec![trashed[2].entry.clone()]);
    }

    /// The threads of a drain share its rate only while they run: each one
    /// that finishes leaves its part to the others, whose limiter takes it
    /// up at the next unlink, and the parts never add up to more than the
    /// rate.
    #[test]
    fn a_finished_thread_leaves_its_part_of_the_rate_to_the_others() {
        let rate = DELETER_CATCHUP_UNLINKS_PER_SECOND;
        let mut pacers = RateShare::split(3)
            .into_iter()
            .map(|share| DrainPacer::fixed(DeleterPace::Catchup).with_share(share))
            .collect::<Vec<_>>();
        assert!(
            pacers
                .iter()
                .all(|pacer| pacer.unlinks_per_second() == Some(rate / 3))
        );
        let mut last = pacers.remove(0);
        let mut limiter = UnlinkLimiter::new(&mut last);
        assert!(limiter.before_unlink());
        assert_eq!(limiter.window.per_second, Some(rate / 3));
        pacers.pop();
        assert_eq!(pacers[0].unlinks_per_second(), Some(rate / 2));
        assert!(limiter.before_unlink());
        assert_eq!(limiter.window.per_second, Some(rate / 2));
        pacers.clear();
        assert!(limiter.before_unlink());
        assert_eq!(limiter.window.per_second, Some(rate));
        assert_eq!(limiter.pace_changes, 0, "the host's pressure did not move");
    }

    /// One entry keeps one of the three threads busy, and is still deleted
    /// at the drain's whole rate, never above it.
    #[test]
    fn one_entry_is_deleted_at_the_whole_rate() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("alone");
        for index in 0..600 {
            std::fs::write(checkout.join(format!("file-{index}")), "x").unwrap();
        }
        let moved = fixture.trash(&checkout, 1).unwrap();
        let mut rows = TrashRows::new();
        rows.entry(moved.trash_dir.clone())
            .or_default()
            .insert(moved.entry.clone(), moved.row);
        let started = Instant::now();
        let report = drain_trash_parallel(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            || DrainPacer::fixed(DeleterPace::Steady).with_ceiling(Some(300)),
            3,
            Some(crate::reclaim::OpenFileSnapshot::Complete(Vec::new())),
            || Some(0),
        );
        let elapsed = started.elapsed();
        assert_eq!(report.entries_removed, 1, "{report:?}");
        assert_eq!(report.initial_unlinks_per_second, Some(300));
        // 600 files at 300 a second: 2 s, and 6 s at a third of the rate.
        assert!(elapsed >= Duration::from_millis(1_600), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(5_500), "{elapsed:?}");
    }

    /// A drain catching up still deletes only recorded entries and never
    /// follows a symlink out of the trash.
    #[test]
    fn a_catching_up_drain_stays_inside_the_trash() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("one");
        let outside = fixture._dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("precious.txt"), "precious\n").unwrap();
        std::os::unix::fs::symlink(&outside, checkout.join("link")).unwrap();
        std::fs::create_dir_all(checkout.join("node_modules/dep")).unwrap();
        for index in 0..20 {
            std::fs::write(
                checkout.join(format!("node_modules/dep/file-{index}.js")),
                "x",
            )
            .unwrap();
        }
        let trashed = fixture.trash(&checkout, 1).unwrap();
        let stranger = trashed.trash_dir.join("0000000000001-9-9-9");
        std::fs::create_dir(&stranger).unwrap();
        std::fs::write(stranger.join("keep.txt"), "not ours\n").unwrap();
        let mut rows = rows_of(&trashed);
        set_scripted_pressure(HostPressure::default());
        let mut pacer = DrainPacer::for_need(DrainNeed::Backlog, scripted_pressure);

        let report = drain_trash_paced(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            &mut pacer,
        );

        assert_eq!(report.entries_removed, 1, "{report:?}");
        assert_eq!(report.pace, Some(DeleterPace::Catchup));
        assert_eq!(report.need, Some(DrainNeed::Backlog));
        assert!(!trashed.path().exists());
        assert_eq!(
            std::fs::read_to_string(outside.join("precious.txt")).unwrap(),
            "precious\n"
        );
        assert!(stranger.join("keep.txt").exists(), "{report:?}");
        assert_eq!(report.unrecognized, 1, "{report:?}");
    }

    /// An entry that failed before goes after the entries that failed
    /// fewer times, whatever its age, so it never holds them up.
    #[test]
    fn a_failing_entry_goes_after_the_others() {
        let mut entries = BTreeMap::new();
        entries.insert("1790000000001-1-1-1".to_string(), row_for_backlog(1, false));
        entries.insert("1790000000002-1-1-2".to_string(), row_for_backlog(0, false));
        entries.insert("1790000000003-1-1-3".to_string(), row_for_backlog(5, false));
        entries.insert("1790000000004-1-1-4".to_string(), row_for_backlog(0, false));
        entries.insert("1790000000000-1-1-0".to_string(), row_for_backlog(0, true));
        entries.insert("not-ours".to_string(), row_for_backlog(0, false));
        assert_eq!(
            drain_order(&entries),
            vec![
                "1790000000002-1-1-2".to_string(),
                "1790000000004-1-1-4".to_string(),
                "1790000000001-1-1-1".to_string(),
                "1790000000003-1-1-3".to_string(),
            ],
            "oldest first among equals; failed entries later; pending and foreign names never"
        );
    }

    /// A move whose environments cannot be destroyed changes nothing: no
    /// row is written and nothing enters the trash.
    #[test]
    fn a_failed_environment_destruction_moves_nothing() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("one");
        FAIL_ENVIRONMENT_DESTROY.with(|flag| flag.set(true));
        let mut recorded = 0;
        let result = move_worktree_to_trash(
            &fixture.repo,
            &fixture.common(),
            &fixture.pool,
            &checkout,
            3,
            &mut |_, _, _| {
                recorded += 1;
                Ok(())
            },
        );
        FAIL_ENVIRONMENT_DESTROY.with(|flag| flag.set(false));
        assert!(result.is_err());
        assert_eq!(recorded, 0, "no pending row");
        assert!(checkout.join("base.txt").exists());
        let entries = std::fs::read_dir(fixture.pool.join(TRASH_DIR))
            .map(|listing| {
                listing
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_name() != TRASH_MARKER)
                    .count()
            })
            .unwrap_or(0);
        assert_eq!(entries, 0, "nothing entered the trash");
    }

    /// Past a retirement's deadline a failed environment destruction no
    /// longer keeps the checkout: it moves and its row says the environments
    /// are still to be reaped.
    #[test]
    fn a_best_effort_move_marks_its_row_environments_pending() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("one");
        FAIL_ENVIRONMENT_DESTROY.with(|flag| flag.set(true));
        let mut recorded = Vec::new();
        let result = {
            let _best_effort = BestEffortEnvironmentsScope::enter();
            move_worktree_to_trash(
                &fixture.repo,
                &fixture.common(),
                &fixture.pool,
                &checkout,
                3,
                &mut |_, _, row| {
                    recorded.push(row);
                    Ok(())
                },
            )
        };
        FAIL_ENVIRONMENT_DESTROY.with(|flag| flag.set(false));
        let trashed = result.unwrap();
        assert!(!checkout.exists(), "the checkout moved");
        assert!(trashed.path().join("base.txt").exists());
        assert!(recorded[0].environments_pending, "{recorded:?}");
        let text = serde_json::to_string(&recorded[0]).unwrap();
        assert!(text.contains("environments_pending"), "{text}");
    }

    /// Move one checkout, capturing its pending row instead of confirming.
    fn move_unconfirmed(fixture: &Fixture, name: &str) -> (TrashedCheckout, TrashRow) {
        let checkout = fixture.checkout(name);
        let mut pending = None;
        let trashed = move_worktree_to_trash(
            &fixture.repo,
            &fixture.common(),
            &fixture.pool,
            &checkout,
            3,
            &mut |_, _, row| {
                pending = Some(row);
                Ok(())
            },
        )
        .unwrap();
        (trashed, pending.expect("a pending row was written first"))
    }

    fn rows_with(trashed: &TrashedCheckout, row: TrashRow) -> TrashRows {
        let mut rows = TrashRows::new();
        rows.entry(trashed.trash_dir.clone())
            .or_default()
            .insert(trashed.entry.clone(), row);
        rows
    }

    /// A drain running while a move is unconfirmed (its creator, this
    /// process, still runs) deletes nothing and keeps the row.
    #[test]
    fn an_unconfirmed_move_is_never_deleted() {
        let fixture = Fixture::new();
        let (trashed, pending) = move_unconfirmed(&fixture, "one");
        assert!(pending.pending);
        assert_eq!(
            (pending.device, pending.inode),
            (trashed.row.device, trashed.row.inode),
            "the source identity survives the rename"
        );
        let mut rows = rows_with(&trashed, pending);
        let report = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );
        assert_eq!(report.entries_removed, 0, "{report:?}");
        assert!(trashed.path().join("base.txt").exists());
        assert_eq!(rows.values().map(BTreeMap::len).sum::<usize>(), 1);
    }

    /// A pending row whose creator is gone is confirmed only when its entry
    /// still has the recorded identity; otherwise the row is dropped and the
    /// entry left alone.
    #[test]
    fn a_dead_creators_pending_row_is_confirmed_only_on_identity() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        child.wait().unwrap();
        let dead = i64::from(child.id());
        let fixture = Fixture::new();

        let (matching, mut row) = move_unconfirmed(&fixture, "one");
        row.creator_pid = dead;
        row.creator_started_ms = 1;
        let mut rows = rows_with(&matching, row);
        let report = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );
        assert_eq!(report.entries_removed, 1, "{report:?}");
        assert!(!matching.path().exists());

        let (mismatched, mut row) = move_unconfirmed(&fixture, "two");
        row.creator_pid = dead;
        row.creator_started_ms = 1;
        row.inode = row.inode.wrapping_add(1);
        let mut rows = rows_with(&mismatched, row);
        let report = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );
        assert_eq!(report.entries_removed, 0, "{report:?}");
        assert!(mismatched.path().join("base.txt").exists());
        assert!(rows.is_empty(), "the unmatched row is dropped");
    }

    /// A pending row whose creator cannot be identified is reported by name
    /// once it is a day old, and left alone.
    #[test]
    fn an_unconfirmable_pending_row_is_reported_after_a_day() {
        let fixture = Fixture::new();
        let (trashed, mut row) = move_unconfirmed(&fixture, "one");
        row.creator_started_ms = 0;
        let old = "0000000000001-3-1-1".to_string();
        std::fs::rename(trashed.path(), trashed.trash_dir.join(&old)).unwrap();
        let mut rows = TrashRows::new();
        rows.entry(trashed.trash_dir.clone())
            .or_default()
            .insert(old.clone(), row);
        let report = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );
        assert_eq!(report.stale_pending, vec![old.clone()]);
        assert_eq!(report.entries_removed, 0);
        assert!(trashed.trash_dir.join(&old).join("base.txt").exists());
        assert_eq!(
            trash_entry_state(&trashed.trash_dir, &old, &row),
            TrashEntryState::Matches
        );
    }

    /// A move records its creator's start time read for this process
    /// alone, the number a process table later reads for it, so the deleter
    /// can prove the creator gone without a day's wait.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_move_records_its_creators_start_time() {
        let fixture = Fixture::new();
        let (_, row) = move_unconfirmed(&fixture, "one");
        assert_eq!(row.creator_pid, i64::from(std::process::id()));
        assert!(row.creator_started_ms > 0, "{row:?}");
        if let Some(table) = crate::session_holder::ProcessTable::snapshot() {
            assert_eq!(
                table.start_epoch_ms(row.creator_pid),
                Some(row.creator_started_ms),
                "the table reads the same start for the creator"
            );
            assert!(!table.proves_gone(row.creator_pid, row.creator_started_ms));
        }
    }

    /// `trash_entry_state` concludes only from a present, private, marked
    /// trash under the row's own directory name: an entry missing there on
    /// the recorded device is `Missing`; on another device, or under a
    /// directory not named as the trash, nothing is concluded; an entry with
    /// another identity is a mismatch with its cause.
    #[test]
    fn the_entry_state_reads_only_the_named_trash_on_the_recorded_device() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout("one");
        let trashed = fixture.trash(&checkout, 7).unwrap();
        let row = trashed.row;
        let trash = trashed.trash_dir.clone();
        assert_eq!(
            trash_entry_state(&trash, &trashed.entry, &row),
            TrashEntryState::Matches
        );
        assert_eq!(
            trash_entry_state(&fixture.pool.join("not-the-trash"), &trashed.entry, &row),
            TrashEntryState::TrashUnavailable,
            "a row under another directory name concludes nothing"
        );
        let absent = "0000000000001-7-1-1";
        assert_eq!(
            trash_entry_state(&trash, absent, &row),
            TrashEntryState::Missing
        );
        let elsewhere = TrashRow {
            device: row.device.wrapping_add(1),
            ..row
        };
        assert_eq!(
            trash_entry_state(&trash, absent, &elsewhere),
            TrashEntryState::TrashUnavailable,
            "no entry on another device than recorded is not proof it is gone"
        );
        assert_eq!(
            trash_entry_state(&trash, &trashed.entry, &elsewhere),
            TrashEntryState::Mismatch(IdentityMismatch::DeviceChanged)
        );
        let other_inode = TrashRow {
            inode: row.inode.wrapping_add(1),
            ..row
        };
        assert_eq!(
            trash_entry_state(&trash, &trashed.entry, &other_inode),
            TrashEntryState::Mismatch(IdentityMismatch::InodeChanged)
        );
        std::fs::write(trash.join(absent), "a file\n").unwrap();
        assert_eq!(
            trash_entry_state(&trash, absent, &row),
            TrashEntryState::Mismatch(IdentityMismatch::NotADirectory)
        );
    }

    /// A confirmed entry present with another identity than recorded that
    /// fails its own rebind proof (here the rows record another device and a
    /// session the entry names do not carry) is never deleted, is reported
    /// with its cause, and leaves the deletable backlog; once it matches
    /// again it is deleted as usual.
    #[test]
    fn a_confirmed_entry_with_another_identity_is_kept_out_of_the_backlog() {
        let fixture = Fixture::new();
        let one = fixture.trash(&fixture.checkout("one"), 7).unwrap();
        let two = fixture.trash(&fixture.checkout("two"), 8).unwrap();
        let mut rows = TrashRows::new();
        for (offset, trashed) in [(1, &one), (2, &two)] {
            rows.entry(trashed.trash_dir.clone()).or_default().insert(
                trashed.entry.clone(),
                TrashRow {
                    device: trashed.row.device.wrapping_add(offset),
                    session_id: trashed.row.session_id + 100,
                    ..trashed.row
                },
            );
        }
        assert_eq!(TrashBacklog::of(&rows).entries, 2);
        let before = rows.clone();
        let report = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );
        assert_eq!(report.entries_removed, 0, "{report:?}");
        assert_eq!(report.unrecognized, 0, "{report:?}");
        assert_eq!(report.identity_changed, 2, "{report:?}");
        assert_eq!(report.rebind.rebound, 0, "{report:?}");
        assert_eq!(
            report.rebind.refused.get("name_not_for_session"),
            Some(&2),
            "{report:?}"
        );
        assert_eq!(
            report.entries_pending, 0,
            "nothing left to delete: {report:?}"
        );
        let mut expected = vec![
            format!("{} (device_changed)", one.entry),
            format!("{} (device_changed)", two.entry),
        ];
        expected.sort();
        let mut named = report.identity_changed_entries.clone();
        named.sort();
        assert_eq!(named, expected);
        for trashed in [&one, &two] {
            assert!(trashed.path().join("base.txt").exists(), "never deleted");
            assert_eq!(
                rows[&trashed.trash_dir][&trashed.entry].identity_mismatch,
                Some(IdentityMismatch::DeviceChanged)
            );
        }
        assert_eq!(TrashBacklog::of(&rows).entries, 0, "out of the backlog");
        let mut stored = before.clone();
        apply_drain_rows(&mut stored, &before, &rows);
        assert_eq!(
            stored[&one.trash_dir][&one.entry].identity_mismatch,
            Some(IdentityMismatch::DeviceChanged),
            "the mark is written back"
        );
        assert_eq!(
            stored[&one.trash_dir][&one.entry].device,
            one.row.device.wrapping_add(1),
            "nothing rebound"
        );

        // The volume comes back under its recorded device number.
        for trashed in [&one, &two] {
            rows.get_mut(&trashed.trash_dir)
                .unwrap()
                .get_mut(&trashed.entry)
                .unwrap()
                .device = trashed.row.device;
        }
        let report = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );
        assert_eq!(report.identity_changed, 0, "{report:?}");
        assert_eq!(report.entries_removed, 2, "{report:?}");
        assert!(!one.path().exists());
        assert!(!two.path().exists());
    }

    /// A process id that no longer runs.
    fn dead_pid() -> i64 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        child.wait().unwrap();
        i64::from(child.id())
    }

    /// A remount as the broker's rows see it: every directory on the volume
    /// (pool, trash, entries) now has a new device number and the same
    /// inodes, so every row recorded under `trash_dir` records the one old
    /// device, `offset` away from the current one. The current device of
    /// the real filesystem is the "new" one; nothing needs privileges.
    fn remount(rows: &mut TrashRows, trash_dir: &Path, offset: u64) {
        for row in rows.get_mut(trash_dir).unwrap().values_mut() {
            row.device = row.device.wrapping_add(offset);
        }
    }

    fn drain_all(rows: &mut TrashRows) -> TrashDrainReport {
        drain_trash(
            rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        )
    }

    /// After a remount, a confirmed row and pending rows are rebound to the
    /// trash's new device: only the device changes, the run that rebinds
    /// deletes and confirms nothing, the write-back applies only the rebind.
    /// The next run deletes the confirmed entry through the usual pinned
    /// checks and confirms the pending row whose creator is gone (then
    /// deletes it); a pending row whose creator still runs is never deleted.
    #[test]
    fn a_remount_rebinds_confirmed_and_pending_rows_without_deleting_them() {
        let fixture = Fixture::new();
        let confirmed = fixture.trash(&fixture.checkout("one"), 7).unwrap();
        let (gone, mut gone_row) = move_unconfirmed(&fixture, "two");
        gone_row.creator_pid = dead_pid();
        gone_row.creator_started_ms = 1;
        let (alive, alive_row) = move_unconfirmed(&fixture, "three");
        let device = confirmed.row.device;
        let mut rows = rows_of(&confirmed);
        let entries = rows.get_mut(&confirmed.trash_dir).unwrap();
        entries.insert(gone.entry.clone(), gone_row);
        entries.insert(alive.entry.clone(), alive_row);
        remount(&mut rows, &confirmed.trash_dir, 1000);
        let before = rows.clone();

        let report = drain_all(&mut rows);
        assert_eq!(report.rebind.rebound, 3, "{report:?}");
        assert_eq!(report.rebind.refused_total(), 0, "{report:?}");
        assert_eq!(report.entries_removed, 0, "nothing deleted: {report:?}");
        assert_eq!(report.unrecognized, 0, "{report:?}");
        assert_eq!(report.identity_changed, 0, "{report:?}");
        for trashed in [&confirmed, &gone, &alive] {
            assert!(trashed.path().join("base.txt").exists());
            let row = rows[&trashed.trash_dir][&trashed.entry];
            let was = before[&trashed.trash_dir][&trashed.entry];
            assert_eq!(
                row,
                TrashRow {
                    device,
                    identity_mismatch: None,
                    environments_pending: false,
                    ..was
                },
                "only the device changed"
            );
        }
        assert!(rows[&gone.trash_dir][&gone.entry].pending, "still pending");

        // The write-back rebinds the stored rows and changes nothing else.
        let mut stored = before.clone();
        apply_drain_rows(&mut stored, &before, &rows);
        assert_eq!(stored, rows);

        let report = drain_all(&mut stored);
        assert_eq!(report.rebind.rebound, 0, "{report:?}");
        assert_eq!(report.entries_removed, 2, "{report:?}");
        assert!(!confirmed.path().exists(), "deleted through the checks");
        assert!(
            !gone.path().exists(),
            "confirmed by its own proofs, then deleted"
        );
        assert!(alive.path().join("base.txt").exists(), "its creator runs");
        assert!(stored[&alive.trash_dir][&alive.entry].pending);
    }

    /// The write-back applies a rebind only onto a stored row that is still
    /// the one the drain read and proved; other rows of the trash, whatever
    /// device they record, neither block nor change it.
    #[test]
    fn a_rebind_is_written_only_onto_an_unchanged_stored_row() {
        let dir = PathBuf::from("/pool").join(TRASH_DIR);
        let name = "0000000000001-7-1-1".to_string();
        let was = TrashRow {
            device: 5,
            ..row_for_backlog(0, false)
        };
        let mut before = TrashRows::new();
        before
            .entry(dir.clone())
            .or_default()
            .insert(name.clone(), was);
        let mut after = before.clone();
        after.get_mut(&dir).unwrap().get_mut(&name).unwrap().device = 9;

        let mut stored = before.clone();
        apply_drain_rows(&mut stored, &before, &after);
        assert_eq!(stored[&dir][&name].device, 9);

        // Someone stored a change meanwhile: no rebind.
        let mut stored = before.clone();
        stored
            .get_mut(&dir)
            .unwrap()
            .get_mut(&name)
            .unwrap()
            .failures = 2;
        apply_drain_rows(&mut stored, &before, &after);
        assert_eq!(stored[&dir][&name].device, 5);

        // A row on a third device appeared meanwhile: this row's own proof
        // still stands, so it is rebound, and the other row is untouched.
        let other = TrashRow { device: 6, ..was };
        let mut stored = before.clone();
        stored
            .get_mut(&dir)
            .unwrap()
            .insert("0000000000002-8-1-1".into(), other);
        apply_drain_rows(&mut stored, &before, &after);
        assert_eq!(stored[&dir][&name].device, 9);
        assert_eq!(stored[&dir]["0000000000002-8-1-1"], other);
    }

    /// No rebind without the row's own proof: another inode on the same
    /// device is another directory (never a remount, nothing counted);
    /// after a remount, another inode, a name whose session is not the
    /// row's, a missing entry, a trash open to others, an unmarked trash, a
    /// marker that is not the broker's or not a regular file are refused,
    /// one count per row, and a refused row never blocks another row's
    /// rebind. A trash reached through a link, or a directory not named as
    /// the trash, concludes nothing; a trash nobody needs rebound is never
    /// judged, so it counts nothing.
    #[test]
    fn a_rebind_is_refused_unless_the_rows_own_proof_holds() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let trashed = fixture.trash(&fixture.checkout("one"), 7).unwrap();
        let trash = trashed.trash_dir.clone();
        let look = |rows: &TrashRows, dir: &PathBuf| {
            let mut tally = RebindTally::default();
            let decided = rebind_rows(dir, &rows[dir], &mut tally);
            (decided, tally)
        };

        // Same device, another inode: not a remount; marked, not rebound.
        let mut rows = rows_with(
            &trashed,
            TrashRow {
                inode: trashed.row.inode.wrapping_add(1),
                ..trashed.row
            },
        );
        assert_eq!(look(&rows, &trash), (Vec::new(), RebindTally::default()));
        let report = drain_all(&mut rows);
        assert_eq!(report.rebind, RebindTally::default(), "{report:?}");
        assert_eq!(
            rows[&trash][&trashed.entry].identity_mismatch,
            Some(IdentityMismatch::InodeChanged)
        );

        // After a remount, another inode: refused.
        let mut rows = rows_with(
            &trashed,
            TrashRow {
                inode: trashed.row.inode.wrapping_add(1),
                ..trashed.row
            },
        );
        remount(&mut rows, &trash, 1000);
        let report = drain_all(&mut rows);
        assert_eq!(report.rebind.rebound, 0, "{report:?}");
        assert_eq!(report.rebind.refused.get("inode_changed"), Some(&1));

        // After a remount, a name made for another session: refused.
        let mut rows = rows_with(
            &trashed,
            TrashRow {
                session_id: 8,
                ..trashed.row
            },
        );
        remount(&mut rows, &trash, 1000);
        let report = drain_all(&mut rows);
        assert_eq!(report.rebind.rebound, 0, "{report:?}");
        assert_eq!(
            report.rebind.refused.get("name_not_for_session"),
            Some(&1),
            "{report:?}"
        );
        assert_eq!(
            rows[&trash][&trashed.entry].identity_mismatch,
            Some(IdentityMismatch::DeviceChanged),
            "held, never deleted"
        );

        // A missing entry is refused and does not block the real one.
        let mut remounted = rows_of(&trashed);
        remounted
            .get_mut(&trash)
            .unwrap()
            .insert("0000000000001-7-1-1".into(), trashed.row);
        remount(&mut remounted, &trash, 1000);
        let (decided, tally) = look(&remounted, &trash);
        assert_eq!(decided, vec![(trashed.entry.clone(), trashed.row.device)]);
        assert_eq!(tally.refused.get("entry_missing"), Some(&1), "{tally:?}");
        assert_eq!(tally.refused_total(), 1, "{tally:?}");
        let mut remounted = rows_of(&trashed);
        remount(&mut remounted, &trash, 1000);

        // A trash open to others: refused per row, but never counted while
        // no row needs a rebind.
        std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (decided, tally) = look(&remounted, &trash);
        assert!(decided.is_empty());
        assert_eq!(tally.refused.get("trash_unverified"), Some(&1), "{tally:?}");
        assert_eq!(
            look(&rows_of(&trashed), &trash),
            (Vec::new(), RebindTally::default()),
            "nothing remounted: the trash is not judged"
        );
        let mut rows = remounted.clone();
        let report = drain_all(&mut rows);
        assert_eq!(report.rebind.rebound, 0, "{report:?}");
        assert_eq!(rows, remounted, "nothing changed");
        std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o700)).unwrap();

        // An unmarked trash, a foreign marker, a marker that is a FIFO (the
        // look must not block on it): refused.
        let marker = trash.join(TRASH_MARKER);
        std::fs::rename(&marker, fixture.pool.join("marker-aside")).unwrap();
        let (decided, tally) = look(&remounted, &trash);
        assert!(decided.is_empty());
        assert_eq!(tally.refused.get("trash_unverified"), Some(&1), "{tally:?}");
        let mut rows = remounted.clone();
        let report = drain_all(&mut rows);
        assert_eq!(report.rebind.rebound, 0, "{report:?}");
        assert_eq!(rows, remounted, "nothing changed");
        std::fs::write(&marker, "not the broker's\n").unwrap();
        assert!(look(&remounted, &trash).0.is_empty());
        std::fs::remove_file(&marker).unwrap();
        let fifo = c_path(&marker).unwrap();
        // SAFETY: `fifo` is NUL-terminated.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (decided, tally) = look(&remounted, &trash);
        assert!(decided.is_empty());
        assert_eq!(tally.refused.get("trash_unverified"), Some(&1), "{tally:?}");
        std::fs::remove_file(&marker).unwrap();
        std::fs::rename(fixture.pool.join("marker-aside"), &marker).unwrap();
        assert_eq!(look(&remounted, &trash).0.len(), 1, "the marker is back");

        // The trash reached through a symbolic link, or a directory not
        // named as the trash: nothing concluded, nothing counted.
        let other_pool = fixture.pool.with_file_name("linked-pool");
        std::fs::create_dir_all(&other_pool).unwrap();
        std::os::unix::fs::symlink(&trash, other_pool.join(TRASH_DIR)).unwrap();
        let linked = other_pool.join(TRASH_DIR);
        let misnamed = fixture.pool.join("not-the-trash");
        for dir in [&linked, &misnamed] {
            let mut rows = TrashRows::new();
            rows.insert(dir.clone(), remounted[&trash].clone());
            assert_eq!(look(&rows, dir), (Vec::new(), RebindTally::default()));
            let before = rows.clone();
            let report = drain_all(&mut rows);
            assert_eq!(report.rebind, RebindTally::default(), "{report:?}");
            assert_eq!(report.entries_removed, 0, "{report:?}");
            assert_eq!(rows, before, "nothing changed");
        }
        assert!(trashed.path().join("base.txt").exists(), "never deleted");
    }

    /// Rows written before several remounts record different old devices:
    /// each row stands on its own proof, so all are rebound (the spread is
    /// counted as an observation), and a row failing its own proof is
    /// refused without blocking them. Rebound entries are then deleted
    /// through the usual checks; the refused one is held.
    #[test]
    fn rows_from_several_remounts_are_each_rebound_on_their_own_proof() {
        let fixture = Fixture::new();
        let trashed = [("a", 7), ("b", 8), ("c", 9), ("d", 10)]
            .map(|(name, session)| fixture.trash(&fixture.checkout(name), session).unwrap());
        let trash = trashed[0].trash_dir.clone();
        let mut rows = TrashRows::new();
        for (index, one) in trashed.iter().enumerate() {
            let offset = 1000 * (index as u64 + 1);
            let inode = if index == 3 {
                one.row.inode.wrapping_add(1)
            } else {
                one.row.inode
            };
            rows.entry(trash.clone()).or_default().insert(
                one.entry.clone(),
                TrashRow {
                    device: one.row.device.wrapping_add(offset),
                    inode,
                    ..one.row
                },
            );
        }
        let before = rows.clone();
        let report = drain_all(&mut rows);
        assert_eq!(report.rebind.rebound, 3, "{report:?}");
        assert_eq!(report.rebind.proven_old_devices_mixed, 1, "{report:?}");
        assert_eq!(report.rebind.refused.get("inode_changed"), Some(&1));
        assert_eq!(report.entries_removed, 0, "{report:?}");
        let mut stored = before.clone();
        apply_drain_rows(&mut stored, &before, &rows);
        for one in &trashed[..3] {
            assert_eq!(stored[&trash][&one.entry].device, one.row.device);
        }
        let report = drain_all(&mut stored);
        assert_eq!(report.entries_removed, 3, "{report:?}");
        for one in &trashed[..3] {
            assert!(!one.path().exists());
        }
        assert!(trashed[3].path().join("base.txt").exists(), "held");
        assert_eq!(
            stored[&trash][&trashed[3].entry].identity_mismatch,
            Some(IdentityMismatch::InodeChanged)
        );
    }

    /// A parallel drain rebinds the rows of every part on their own proofs
    /// and deletes none of them in that run; the next run deletes them.
    #[test]
    fn a_parallel_drain_rebinds_without_deleting() {
        let fixture = Fixture::new();
        let trashed = ["a", "b", "c", "d", "e"]
            .map(|name| fixture.trash(&fixture.checkout(name), 7).unwrap());
        let trash = trashed[0].trash_dir.clone();
        let mut rows = TrashRows::new();
        for one in &trashed {
            rows.entry(trash.clone())
                .or_default()
                .insert(one.entry.clone(), one.row);
        }
        remount(&mut rows, &trash, 1000);
        let before = rows.clone();
        let parallel = |rows: &mut TrashRows| {
            drain_trash_parallel(
                rows,
                Instant::now() + Duration::from_secs(600),
                || DrainPacer::fixed(DeleterPace::Unpaced),
                3,
                None,
                || None,
            )
        };
        let report = parallel(&mut rows);
        assert_eq!(report.rebind.rebound, 5, "{report:?}");
        assert_eq!(report.entries_removed, 0, "{report:?}");
        let mut stored = before.clone();
        apply_drain_rows(&mut stored, &before, &rows);
        assert!(
            stored[&trash]
                .values()
                .all(|row| row.device == trashed[0].row.device)
        );
        let report = parallel(&mut stored);
        assert_eq!(report.entries_removed, 5, "{report:?}");
        assert!(trashed.iter().all(|one| !one.path().exists()));
    }

    /// A mover's late confirmation writes its row back with the old device
    /// over a rebind: the next run rebinds it again, and the write-back
    /// never applies a rebind onto that changed stored row.
    #[test]
    fn a_confirmation_over_a_rebind_is_rebound_again() {
        let fixture = Fixture::new();
        let (trashed, pending) = move_unconfirmed(&fixture, "one");
        let mut rows = rows_with(&trashed, pending);
        remount(&mut rows, &trashed.trash_dir, 1000);
        let before = rows.clone();
        let report = drain_all(&mut rows);
        assert_eq!(report.rebind.rebound, 1, "{report:?}");
        // The mover confirms meanwhile, with its old-device row.
        let confirmed = TrashRow {
            pending: false,
            ..before[&trashed.trash_dir][&trashed.entry]
        };
        let mut stored = rows_with(&trashed, confirmed);
        apply_drain_rows(&mut stored, &before, &rows);
        assert_eq!(
            stored[&trashed.trash_dir][&trashed.entry], confirmed,
            "the changed stored row is left as the mover wrote it"
        );
        let report = drain_all(&mut stored);
        assert_eq!(report.rebind.rebound, 1, "{report:?}");
        assert_eq!(report.entries_removed, 0, "{report:?}");
        let rebound = stored[&trashed.trash_dir][&trashed.entry];
        assert_eq!(
            (rebound.device, rebound.pending),
            (trashed.row.device, false)
        );
        let report = drain_all(&mut stored);
        assert_eq!(report.entries_removed, 1, "{report:?}");
    }

    /// A pending row whose creator is gone and whose entry has the recorded
    /// inode on another device but fails its own rebind proof is kept and
    /// marked, never dropped while the entry exists, so the entry never
    /// turns unrecognized; another pending row in the same trash, on another
    /// old device, is rebound meanwhile. Once the first row's proof holds it
    /// is rebound too.
    #[test]
    fn a_pending_row_on_another_device_is_never_dropped_while_its_entry_exists() {
        let fixture = Fixture::new();
        let dead = dead_pid();
        let (one, mut one_row) = move_unconfirmed(&fixture, "one");
        let (two, mut two_row) = move_unconfirmed(&fixture, "two");
        for row in [&mut one_row, &mut two_row] {
            row.creator_pid = dead;
            row.creator_started_ms = 1;
        }
        let mut rows = rows_with(
            &one,
            TrashRow {
                device: one_row.device.wrapping_add(1000),
                session_id: one_row.session_id + 100,
                ..one_row
            },
        );
        rows.get_mut(&two.trash_dir).unwrap().insert(
            two.entry.clone(),
            TrashRow {
                device: two_row.device.wrapping_add(2000),
                ..two_row
            },
        );
        let report = drain_all(&mut rows);
        assert_eq!(report.rebind.refused.get("name_not_for_session"), Some(&1));
        assert_eq!(report.rebind.rebound, 1, "{report:?}");
        assert_eq!(report.entries_removed, 0, "{report:?}");
        assert_eq!(report.identity_changed, 1, "{report:?}");
        let held = rows[&one.trash_dir][&one.entry];
        assert!(held.pending, "kept, not dropped or confirmed: {held:?}");
        assert_eq!(
            held.identity_mismatch,
            Some(IdentityMismatch::DeviceChanged)
        );
        assert_eq!(
            report.entries_pending, 1,
            "only the rebound row: {report:?}"
        );

        let report = drain_all(&mut rows);
        assert_eq!(report.unrecognized, 0, "never stranded: {report:?}");
        assert_eq!(report.entries_removed, 1, "the rebound one: {report:?}");
        assert!(!two.path().exists());
        assert!(one.path().join("base.txt").exists());

        // The first row's record is put right: it is rebound (its mark
        // cleared, still pending), then confirmed and deleted.
        rows.get_mut(&one.trash_dir)
            .unwrap()
            .get_mut(&one.entry)
            .unwrap()
            .session_id = one_row.session_id;
        let report = drain_all(&mut rows);
        assert_eq!(report.rebind.rebound, 1, "{report:?}");
        let rebound = rows[&one.trash_dir][&one.entry];
        assert_eq!(
            (rebound.device, rebound.pending, rebound.identity_mismatch),
            (one_row.device, true, None)
        );
        assert!(
            one.path().join("base.txt").exists(),
            "not deleted by the rebind"
        );
        let report = drain_all(&mut rows);
        assert_eq!(report.entries_removed, 1, "{report:?}");
        assert!(!one.path().exists());
    }

    /// An identity mark survives a binary that does not know the field: an
    /// older reader ignores it and writes the row back without it (the next
    /// look sets it again), and a row without it reads as unmarked.
    #[test]
    fn an_identity_mark_round_trips_through_a_reader_without_the_field() {
        #[derive(serde::Serialize, serde::Deserialize)]
        struct OlderTrashRow {
            device: u64,
            inode: u64,
            session_id: i64,
            #[serde(default)]
            failures: u32,
            #[serde(default)]
            pending: bool,
            #[serde(default)]
            creator_pid: i64,
            #[serde(default)]
            creator_started_ms: i64,
            #[serde(default)]
            stripped: bool,
        }
        let marked = TrashRow {
            identity_mismatch: Some(IdentityMismatch::DeviceChanged),
            environments_pending: false,
            ..row_for_backlog(0, false)
        };
        let text = serde_json::to_string(&marked).unwrap();
        assert!(
            text.contains("\"identity_mismatch\":\"device_changed\""),
            "{text}"
        );
        let back: TrashRow = serde_json::from_str(&text).unwrap();
        assert_eq!(back, marked);
        let older: OlderTrashRow = serde_json::from_str(&text).unwrap();
        let rewritten = serde_json::to_string(&older).unwrap();
        let reread: TrashRow = serde_json::from_str(&rewritten).unwrap();
        assert_eq!(reread.identity_mismatch, None);
        assert_eq!((reread.device, reread.inode), (marked.device, marked.inode));
        let unmarked = serde_json::to_string(&row_for_backlog(0, false)).unwrap();
        assert!(!unmarked.contains("identity_mismatch"), "{unmarked}");
    }

    /// A process table proves a creator gone only when it lists no process
    /// with the pid, or one that provably started at another time: a listed
    /// start it cannot read (a localized `ps` text) proves nothing.
    #[test]
    fn an_unreadable_listed_start_never_proves_a_creator_gone() {
        let started = crate::session_holder::lstart_epoch_ms("Mon Jan 1 00:00:00 2024").unwrap();
        let table = crate::session_holder::ProcessTable::parse(
            "    7     1 Mon Jan 1 00:00:00 2024 creator\n    8     1 lun. 16 nov. 14:09:50 2026 creator\n",
        );
        assert!(!table.proves_gone(7, started), "same pid, same start");
        assert!(table.proves_gone(7, started + 10_000), "the pid was reused");
        assert!(!table.proves_gone(8, started), "an unreadable start");
        assert!(table.proves_gone(9, started), "no such pid");
        assert!(!table.proves_gone(9, 0), "an unknown start proves nothing");
        let row = TrashRow {
            creator_pid: 8,
            creator_started_ms: started,
            ..row_for_backlog(0, true)
        };
        assert!(!creator_gone(&row, Some(&table)));
        assert!(!creator_gone(&row, None));
    }

    /// The rename never replaces an existing destination, so a failed move
    /// leaves the checkout where it was.
    #[test]
    fn the_rename_never_replaces_a_destination() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("source")).unwrap();
        std::fs::write(dir.path().join("source/file"), "kept\n").unwrap();
        std::fs::create_dir(dir.path().join("taken")).unwrap();
        let fd = open_dir_nofollow(dir.path()).unwrap();
        assert!(rename_noreplace(fd.as_raw_fd(), "source", fd.as_raw_fd(), "taken").is_err());
        assert!(dir.path().join("source/file").exists());
        rename_noreplace(fd.as_raw_fd(), "source", fd.as_raw_fd(), "moved").unwrap();
        assert!(dir.path().join("moved/file").exists());
    }

    /// A trash whose listing fails is skipped with its rows kept, not
    /// treated as empty.
    #[test]
    fn an_unreadable_trash_keeps_its_rows() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let trashed = fixture.trash(&fixture.checkout("one"), 1).unwrap();
        let mut rows = rows_of(&trashed);
        std::fs::set_permissions(&trashed.trash_dir, std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let readable_anyway = std::fs::read_dir(&trashed.trash_dir).is_ok();
        let report = drain_trash(
            &mut rows,
            Instant::now() + Duration::from_secs(600),
            DeleterPace::Unpaced,
        );
        std::fs::set_permissions(&trashed.trash_dir, std::fs::Permissions::from_mode(0o700))
            .unwrap();
        if readable_anyway {
            // A privileged runner reads it regardless; nothing to show.
            return;
        }
        assert_eq!(report.entries_removed, 0);
        assert_eq!(report.invalid_trash_dirs, 1, "{report:?}");
        assert_eq!(rows.values().map(BTreeMap::len).sum::<usize>(), 1);
        assert!(trashed.path().exists());
    }

    /// The pace follows disk pressure and load, never memory: below the
    /// headroom it is unpaced, under load it keeps the floor.
    #[test]
    fn the_pace_ignores_memory_and_keeps_a_floor() {
        assert_eq!(DeleterPace::for_host(true, true), DeleterPace::Unpaced);
        assert_eq!(DeleterPace::for_host(true, false), DeleterPace::Unpaced);
        assert_eq!(DeleterPace::for_host(false, true), DeleterPace::Floor);
        assert_eq!(DeleterPace::for_host(false, false), DeleterPace::Steady);
        assert_eq!(DeleterPace::Unpaced.unlinks_per_second(), None);
        assert_eq!(
            DeleterPace::Floor.unlinks_per_second(),
            Some(DELETER_FLOOR_UNLINKS_PER_SECOND)
        );
        const { assert!(DELETER_FLOOR_UNLINKS_PER_SECOND >= 200) };
    }

    /// The deleter runs with the worker's pacer set aside, so memory
    /// pressure (which that pacer acts on) cannot stop it.
    #[test]
    fn the_deleter_runs_without_the_memory_pacer() {
        let installed_inside = crate::gc::unattended_pacing::without_pacer(
            crate::gc::unattended_pacing::pacer_installed,
        );
        assert!(!installed_inside);
    }

    /// Entry names: only the broker's own format qualifies.
    #[test]
    fn only_the_broker_entry_name_format_qualifies() {
        assert!(is_broker_entry_name("1790000000000-12-345-6"));
        assert!(!is_broker_entry_name("179000000000-12-345-6"));
        assert!(!is_broker_entry_name("1790000000000-12-345"));
        assert!(!is_broker_entry_name("1790000000000-12-x-6"));
        assert!(!is_broker_entry_name(".aethyme-trash-marker"));
    }

    /// A lock file left by a holder that is gone (its descriptor closed, as a
    /// dead process's is) is taken over; a held lock is not.
    #[test]
    fn a_dead_deleter_lock_owner_is_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DELETER_LOCK_FILE);
        std::fs::write(&path, "pid 999999 since 1\n").unwrap();
        let first = try_deleter_lock(&path).unwrap();
        assert!(
            first.is_some(),
            "a stale holder line does not keep anyone out"
        );
        assert!(
            try_deleter_lock(&path).unwrap().is_none(),
            "a live holder does"
        );
        drop(first);
        assert!(try_deleter_lock(&path).unwrap().is_some());
        let holder = std::fs::read_to_string(&path).unwrap();
        assert!(
            holder.starts_with(&format!("pid {}", std::process::id())),
            "{holder}"
        );
    }

    /// A pool holding one checkout with `vendor/deps` in it.
    fn strip_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let pool = dir.path().join("pool");
        let worktree = pool.join("checkout");
        std::fs::create_dir_all(worktree.join("vendor/deps")).unwrap();
        (dir, pool, worktree)
    }

    fn strip_failure(
        pool: &Path,
        worktree: &Path,
        record: &mut dyn FnMut(&Path, &str, TrashRow) -> Result<(), &'static str>,
    ) -> StripMoveFailure {
        match move_directory_to_trash(pool, worktree, "vendor/deps", 7, record) {
            Err(StripMoveRefusal::Failed(failure)) => failure,
            other => panic!("expected a failed move, got {other:?}"),
        }
    }

    #[test]
    fn a_strip_move_outside_the_pool_fails_at_the_pool_step() {
        let (_dir, pool, worktree) = strip_fixture();
        let elsewhere = pool.join("nested");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let moved = elsewhere.join("checkout");
        std::fs::rename(&worktree, &moved).unwrap();
        let failure = strip_failure(&pool, &moved, &mut |_, _, _| Ok(()));
        assert_eq!(failure.key(), "pool.not_in_pool");
        assert_eq!(
            failure.counter(),
            "checkout_strip_move_failed_pool_not_in_pool"
        );
    }

    #[test]
    fn a_strip_move_with_a_refused_trash_fails_at_the_trash_open_step() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, pool, worktree) = strip_fixture();
        open_trash(&pool).unwrap();
        std::fs::set_permissions(pool.join(TRASH_DIR), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let failure = strip_failure(&pool, &worktree, &mut |_, _, _| Ok(()));
        assert_eq!(failure.key(), "trash_open.not_private");
        assert_eq!(
            failure.counter(),
            "checkout_strip_move_failed_trash_open_not_private"
        );
        assert!(worktree.join("vendor/deps").is_dir());
    }

    #[test]
    fn a_strip_move_whose_record_fails_keeps_the_directory_and_names_the_cause() {
        let (_dir, pool, worktree) = strip_fixture();
        for cause in ["cas_exhausted", "store_error"] {
            let failure = strip_failure(&pool, &worktree, &mut |_, _, _| Err(cause));
            assert_eq!(failure.key(), format!("record_pending.{cause}"));
            assert_eq!(
                failure.counter(),
                format!("checkout_strip_move_failed_record_pending_{cause}")
            );
            assert!(worktree.join("vendor/deps").is_dir());
        }
    }

    #[test]
    fn a_strip_move_the_filesystem_refuses_fails_at_the_rename_step() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: `geteuid` has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return; // root ignores directory permissions
        }
        let (_dir, pool, worktree) = strip_fixture();
        let vendor = worktree.join("vendor");
        std::fs::set_permissions(&vendor, std::fs::Permissions::from_mode(0o555)).unwrap();
        let failure = strip_failure(&pool, &worktree, &mut |_, _, _| Ok(()));
        std::fs::set_permissions(&vendor, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(failure.key(), "rename.denied");
        assert_eq!(
            failure.counter(),
            "checkout_strip_move_failed_rename_denied"
        );
        assert!(worktree.join("vendor/deps").is_dir());
    }

    #[test]
    fn a_strip_move_stat_failure_and_unlisted_causes_map_to_fixed_counters() {
        let stat = StripMoveFailure::io(
            StripMoveStep::Stat,
            &std::io::Error::from_raw_os_error(libc::EIO),
        );
        assert_eq!(stat.key(), "stat.io");
        assert_eq!(stat.counter(), "checkout_strip_move_failed_stat_io");
        let unlisted = StripMoveFailure {
            step: StripMoveStep::RecordPending,
            cause: "no_space",
            message: String::new(),
        };
        assert_eq!(unlisted.counter(), "checkout_strip_move_failed_other");
    }

    mod lane_lock_reap {
        use super::*;

        const KEY: &str = "0123456789abcdef";

        fn lock_path(host: &Path, prefix: &str, key: &str) -> PathBuf {
            host.join(format!("{prefix}-{key}.lock"))
        }

        fn aged(path: &Path, age: Duration) {
            let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_modified(std::time::SystemTime::now() - age)
                .unwrap();
        }

        fn reap(host: &Path) -> LaneLockReap {
            reap_idle_lane_locks(
                host,
                std::time::SystemTime::now(),
                Duration::from_secs(24 * 3600),
                500,
            )
        }

        #[test]
        fn old_unheld_lock_is_removed_for_both_prefixes() {
            let host = tempfile::tempdir().unwrap();
            let a = lock_path(host.path(), "checkout-retirement-lane", KEY);
            let b = lock_path(host.path(), "checkout-trash-catchup", KEY);
            for path in [&a, &b] {
                std::fs::write(path, "").unwrap();
                aged(path, Duration::from_secs(48 * 3600));
            }
            let report = reap(host.path());
            assert_eq!(report.removed, 2);
            assert!(!a.exists() && !b.exists());
        }

        #[test]
        fn held_lock_is_kept() {
            let host = tempfile::tempdir().unwrap();
            let path = lock_path(host.path(), "checkout-retirement-lane", KEY);
            std::fs::write(&path, "").unwrap();
            aged(&path, Duration::from_secs(48 * 3600));
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .unwrap();
            let held = crate::file_lock::ExclusiveFileLock::try_acquire(file)
                .unwrap()
                .unwrap();
            let report = reap(host.path());
            assert_eq!((report.removed, report.held), (0, 1));
            assert!(path.exists());
            drop(held);
        }

        #[test]
        fn young_lock_and_fixed_name_files_are_kept() {
            let host = tempfile::tempdir().unwrap();
            let young = lock_path(host.path(), "checkout-retirement-lane", KEY);
            std::fs::write(&young, "").unwrap();
            let fixed = host.path().join("checkout-trash-catchup.lock");
            std::fs::write(&fixed, "").unwrap();
            aged(&fixed, Duration::from_secs(48 * 3600));
            let report = reap(host.path());
            assert_eq!((report.removed, report.young), (0, 1));
            assert!(young.exists() && fixed.exists());
        }

        #[test]
        fn pass_is_bounded_and_defers_the_rest() {
            let host = tempfile::tempdir().unwrap();
            for n in 0..5 {
                let path = lock_path(
                    host.path(),
                    "checkout-retirement-lane",
                    &format!("{n:016x}"),
                );
                std::fs::write(&path, "").unwrap();
                aged(&path, Duration::from_secs(48 * 3600));
            }
            let report = reap_idle_lane_locks(
                host.path(),
                std::time::SystemTime::now(),
                Duration::from_secs(24 * 3600),
                2,
            );
            assert_eq!((report.removed, report.deferred), (2, 3));
        }

        #[test]
        fn take_after_reap_creates_a_fresh_lane_lock() {
            let host = tempfile::tempdir().unwrap();
            let path = lock_path(host.path(), "checkout-retirement-lane", KEY);
            let repo = host.path().join("repo");
            drop(try_catchup_lane_lock(&path, &repo).unwrap().unwrap());
            aged(&path, Duration::from_secs(48 * 3600));
            assert_eq!(reap(host.path()).removed, 1);
            let lock = try_catchup_lane_lock(&path, &repo)
                .unwrap()
                .expect("free after reap");
            assert!(matches!(
                probe_catchup_lane_lock(&path),
                CatchupLaneProbe::Held(_)
            ));
            drop(lock);
        }

        /// The take opened and locked the old file, then the reaper's unlink
        /// and a rival's creation of a fresh file landed before the path
        /// check: the take must end up holding the path's current file, and
        /// a second take must then find it held (never two holders).
        #[test]
        fn acquisition_after_concurrent_reap_never_shares_a_lane() {
            let host = tempfile::tempdir().unwrap();
            let path = lock_path(host.path(), "checkout-retirement-lane", KEY);
            let repo = host.path().join("repo");
            drop(try_catchup_lane_lock(&path, &repo).unwrap().unwrap());
            let rival_path = path.clone();
            let rival: std::rc::Rc<
                std::cell::RefCell<Option<crate::file_lock::ExclusiveFileLock>>,
            > = Default::default();
            let rival_slot = rival.clone();
            let mut fired = false;
            AFTER_LANE_LOCK_HOOK.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    if fired {
                        return;
                    }
                    fired = true;
                    std::fs::remove_file(&rival_path).unwrap();
                    let file = std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .create(true)
                        .truncate(false)
                        .open(&rival_path)
                        .unwrap();
                    *rival_slot.borrow_mut() =
                        crate::file_lock::ExclusiveFileLock::try_acquire(file).unwrap();
                }));
            });
            let taken = try_catchup_lane_lock(&path, &repo).unwrap();
            AFTER_LANE_LOCK_HOOK.with(|hook| *hook.borrow_mut() = None);
            // The rival holds the fresh file, so the retry must report busy.
            assert!(rival.borrow().is_some());
            assert!(taken.is_none(), "taker shared the rival's lane");
            drop(rival.borrow_mut().take());
            let again = try_catchup_lane_lock(&path, &repo)
                .unwrap()
                .expect("free again");
            assert!(try_catchup_lane_lock(&path, &repo).unwrap().is_none());
            drop(again);
        }

        /// A probe that locked the old file, then lost it to the reaper's
        /// unlink and a taker's fresh file, must not report the lane free.
        #[test]
        fn probe_after_concurrent_reap_sees_the_new_holder() {
            let host = tempfile::tempdir().unwrap();
            let path = lock_path(host.path(), "checkout-retirement-lane", KEY);
            let repo = host.path().join("repo");
            drop(try_catchup_lane_lock(&path, &repo).unwrap().unwrap());
            let taker: std::rc::Rc<std::cell::RefCell<Option<CatchupLaneLock>>> =
                Default::default();
            let (slot, taker_path, taker_repo) = (taker.clone(), path.clone(), repo.clone());
            let mut fired = false;
            AFTER_LANE_LOCK_HOOK.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    if fired {
                        return;
                    }
                    fired = true;
                    std::fs::remove_file(&taker_path).unwrap();
                    *slot.borrow_mut() = try_catchup_lane_lock(&taker_path, &taker_repo).unwrap();
                }));
            });
            let probed = probe_catchup_lane_lock(&path);
            AFTER_LANE_LOCK_HOOK.with(|hook| *hook.borrow_mut() = None);
            assert!(taker.borrow().is_some(), "taker holds the fresh file");
            assert!(
                matches!(probed, CatchupLaneProbe::Held(_)),
                "probe reported {probed:?} while a taker holds the lane"
            );
        }

        /// Reaper and takers race on one path with no minimum age: at no
        /// instant do two takers hold the lane.
        #[test]
        fn racing_reaper_and_takers_keep_the_lane_exclusive() {
            use std::sync::atomic::{AtomicBool, AtomicUsize};
            let host = tempfile::tempdir().unwrap();
            let path = lock_path(host.path(), "checkout-retirement-lane", KEY);
            let holders = std::sync::Arc::new(AtomicUsize::new(0));
            let violations = std::sync::Arc::new(AtomicUsize::new(0));
            let stop = std::sync::Arc::new(AtomicBool::new(false));
            let takers: Vec<_> = (0..4)
                .map(|_| {
                    let (path, holders, violations, stop) = (
                        path.clone(),
                        holders.clone(),
                        violations.clone(),
                        stop.clone(),
                    );
                    std::thread::spawn(move || {
                        while !stop.load(Ordering::Relaxed) {
                            if let Ok(Some(lock)) = try_catchup_lane_lock(&path, Path::new("/repo"))
                            {
                                if holders.fetch_add(1, Ordering::SeqCst) != 0 {
                                    violations.fetch_add(1, Ordering::SeqCst);
                                }
                                std::thread::yield_now();
                                holders.fetch_sub(1, Ordering::SeqCst);
                                drop(lock);
                            }
                        }
                    })
                })
                .collect();
            let deadline = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < deadline {
                reap_idle_lane_locks(
                    host.path(),
                    std::time::SystemTime::now(),
                    Duration::ZERO,
                    500,
                );
            }
            stop.store(true, Ordering::Relaxed);
            for taker in takers {
                taker.join().unwrap();
            }
            assert_eq!(violations.load(Ordering::SeqCst), 0);
        }
    }
}
