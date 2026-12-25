//! Narrow per-checkout claims that let `broker start` run `git worktree add`
//! outside the repository-wide lifecycle lock.
//!
//! `start` used to hold the lifecycle lock from slug selection through
//! `git worktree add` and session registration, so every other start, finish
//! and cleanup in the repository waited for the slowest checkout. Now the
//! wide lock covers only the cheap, repository-wide decisions: reaping dead
//! reservations, choosing a unique slug, and recording this start's
//! reservation. The slow work then runs under the reservation alone.
//!
//! A reservation is one file, `.aethyme/run/start-reservations/<slug>.lock`,
//! that its start holds an exclusive `flock` on, plus the destination
//! directory, created empty while the wide lock is held.
//!
//! Invariants:
//!
//! 1. A reservation file and its destination directory are created only
//!    under the wide lifecycle lock, file first. So any destination a
//!    reservation created is covered by that file until the file is removed.
//! 2. Liveness is the `flock` itself: the kernel releases it when the owning
//!    process exits, however it exits. A reservation whose lock can be taken
//!    belongs to a dead start. There is no heartbeat or reap interval: the next
//!    start (under the wide lock) reaps it.
//! 3. Reaping runs only under the wide lock, so it never races a new
//!    reservation. It removes the destination only while that destination is
//!    an empty directory, and the branch only while the destination holds no
//!    `.git` and the branch still names the recorded base. Anything more
//!    (a partial or complete checkout) is left to the existing recovery
//!    lanes, exactly as when a start died under the wide lock.
//! 4. A start releases its reservation only after its session row is
//!    committed (row-based protection then applies) or after its own rollback
//!    finished. Release unlinks the file before unlocking it, and every remover
//!    first checks that the path still names the inode it locked, so a release
//!    racing a reaper can neither unlink a newer reservation nor delete
//!    anything the reaper would not delete for a dead start.
//! 5. Slug selection treats a reserved slug as taken even before its
//!    destination or branch exists, so two starts never pick the same path or
//!    branch.

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

mod paths;
mod queries;
mod reap;
mod record_files;
mod refusal;
mod release;
mod reserve;
mod seams;

use paths::existing_reservations_directory;
use paths::reservation_path;
use paths::reservations_directory;
pub(crate) use queries::live_reserved_paths;
pub(crate) use queries::path_is_reserved;
pub(crate) use queries::slug_is_reserved;
pub(crate) use reap::reap_stale;
use record_files::comparable;
use record_files::open_existing;
use record_files::read_record;
use record_files::same_inode;
pub(crate) use refusal::refuse_if_start_in_progress;
pub(crate) use reserve::reserve;
pub(crate) use seams::recorded_path_reuse_allowed;
pub(crate) use seams::run_before_add_hook;

const START_RESERVATIONS_DIR: &str = "start-reservations";

const RESERVATION_SUFFIX: &str = ".lock";

const MAX_RECORD_BYTES: u64 = 8192;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ReservationRecord {
    pub(crate) pid: u32,
    /// The owner's process start time, for diagnostics only; liveness is the
    /// lock (invariant 2).
    #[serde(default)]
    pub(crate) process_start: u64,
    pub(crate) worktree_path: PathBuf,
    pub(crate) branch: String,
    pub(crate) base: String,
    pub(crate) created_at_ms: i64,
}

/// The reason every removal lane records when it refuses a reserved path.
pub(crate) const START_IN_PROGRESS: &str = "start_in_progress";

/// Destinations this process holds reservations for. Its own rollback may
/// remove them; every other remover refuses (see [`refuse_if_start_in_progress`]).
fn held_here() -> &'static std::sync::Mutex<std::collections::BTreeSet<PathBuf>> {
    static HELD: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<PathBuf>>> =
        std::sync::OnceLock::new();
    HELD.get_or_init(Default::default)
}

/// A live reservation held by this process. Dropping it releases it.
#[derive(Debug)]
pub(crate) struct StartReservation {
    file: Option<File>,
    lock_path: PathBuf,
    worktree_path: Option<PathBuf>,
}

impl Drop for StartReservation {
    fn drop(&mut self) {
        self.release_inner();
    }
}

/// Outcome of creating a reservation.
#[derive(Debug)]
pub(crate) enum Reserve {
    Reserved(StartReservation),
    /// Someone else holds the slug or its destination already exists.
    Taken,
}

/// What reaping dead reservations did.
#[derive(Debug, Default)]
pub(crate) struct ReapReport {
    pub(crate) reaped: usize,
    pub(crate) removed_directories: usize,
    pub(crate) removed_branches: usize,
    /// Reservations kept because their leftovers need the recovery lanes.
    pub(crate) retained: Vec<String>,
}

/// Test seam: runs once, on this thread, after `start` released the
/// lifecycle claim and before `git worktree add`, with the reserved
/// destination and branch.
#[cfg(test)]
pub(crate) type BeforeAddHook = Box<dyn FnOnce(&Path, &str)>;

#[cfg(test)]
thread_local! {
    static BEFORE_ADD_HOOK: std::cell::RefCell<Option<BeforeAddHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_before_add_hook(hook: BeforeAddHook) {
    BEFORE_ADD_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
}

#[cfg(test)]
thread_local! {
    static RECORDED_PATH_REUSE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test seam for fixtures that need a successor checkout at a predecessor's
/// exact path (as adoption or reuse produces): while the guard lives, `start`
/// on this thread may hand out a path an old session row records.
#[cfg(test)]
pub(crate) struct AllowRecordedPathReuse(());

#[cfg(test)]
impl AllowRecordedPathReuse {
    pub(crate) fn enter() -> Self {
        RECORDED_PATH_REUSE.with(|flag| flag.set(true));
        Self(())
    }
}

#[cfg(test)]
impl Drop for AllowRecordedPathReuse {
    fn drop(&mut self) {
        RECORDED_PATH_REUSE.with(|flag| flag.set(false));
    }
}

/// What a killed start leaves: a reservation file whose lock nobody holds.
#[cfg(test)]
pub(crate) fn write_dead_reservation(
    main_root: &Path,
    slug: &str,
    destination: &Path,
    branch: &str,
    base: &str,
) {
    let directory = reservations_directory(main_root).unwrap();
    let record = ReservationRecord {
        pid: 0,
        process_start: 0,
        worktree_path: destination.to_path_buf(),
        branch: branch.to_string(),
        base: base.into(),
        created_at_ms: 0,
    };
    std::fs::write(
        reservation_path(&directory, slug),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
}

/// What a start running in another process holds: a reservation whose lock
/// is held, but not one this process's own rollback may remove. Dropping the
/// returned file releases it.
#[cfg(test)]
pub(crate) fn hold_foreign_reservation(
    main_root: &Path,
    slug: &str,
    destination: &Path,
    branch: &str,
    base: &str,
) -> File {
    write_dead_reservation(main_root, slug, destination, branch, base);
    let directory = reservations_directory(main_root).unwrap();
    let file = open_existing(&reservation_path(&directory, slug)).unwrap();
    file.lock().unwrap();
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_root() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".aethyme/run")).unwrap();
        tmp
    }

    #[test]
    fn a_reservation_takes_the_slug_and_creates_an_empty_destination() {
        let root = main_root();
        let destination = root.path().join("pool/task");
        let Reserve::Reserved(reservation) =
            reserve(root.path(), "task", &destination, "agent/task", "base").unwrap()
        else {
            panic!("first reservation must succeed");
        };
        assert!(destination.is_dir());
        assert!(slug_is_reserved(root.path(), "task"));
        assert!(path_is_reserved(root.path(), &destination));
        assert_eq!(live_reserved_paths(root.path()), vec![destination.clone()]);
        assert!(matches!(
            reserve(root.path(), "task", &destination, "agent/task", "base").unwrap(),
            Reserve::Taken
        ));
        // This process's own reservation is its rollback's to remove.
        assert!(refuse_if_start_in_progress(root.path(), &destination).is_ok());
        reservation.release();
        assert!(!slug_is_reserved(root.path(), "task"));
        assert!(!path_is_reserved(root.path(), &destination));
    }

    #[test]
    fn another_start_s_reservation_is_refused_with_start_in_progress() {
        let root = main_root();
        let destination = root.path().join("pool/task");
        std::fs::create_dir_all(&destination).unwrap();
        let held = hold_foreign_reservation(root.path(), "task", &destination, "agent/task", "b");
        let reason = refuse_if_start_in_progress(root.path(), &destination).unwrap_err();
        assert!(reason.starts_with(START_IN_PROGRESS), "{reason}");
        drop(held);
        assert!(refuse_if_start_in_progress(root.path(), &destination).is_ok());
    }

    #[test]
    fn an_existing_destination_is_never_reserved() {
        let root = main_root();
        let destination = root.path().join("pool/task");
        std::fs::create_dir_all(&destination).unwrap();
        assert!(matches!(
            reserve(root.path(), "task", &destination, "agent/task", "base").unwrap(),
            Reserve::Taken
        ));
        assert!(!slug_is_reserved(root.path(), "task"));
    }

    #[test]
    fn a_live_reservation_is_never_reaped() {
        let root = main_root();
        let destination = root.path().join("pool/task");
        let Reserve::Reserved(_reservation) =
            reserve(root.path(), "task", &destination, "agent/task", "base").unwrap()
        else {
            panic!("reservation must succeed");
        };
        let report = reap_stale(
            root.path(),
            |_| panic!("a live reservation's branch is never inspected"),
            |_, _| panic!("a live reservation's branch is never deleted"),
        );
        assert_eq!(report.reaped, 0);
        assert!(destination.is_dir());
        assert!(slug_is_reserved(root.path(), "task"));
    }

    fn dead_reservation(root: &Path, slug: &str, destination: &Path, base: &str) {
        write_dead_reservation(root, slug, destination, &format!("agent/{slug}"), base);
    }

    #[test]
    fn a_dead_reservation_is_reaped_and_its_empty_leftovers_removed() {
        let root = main_root();
        let destination = root.path().join("pool/task");
        std::fs::create_dir_all(&destination).unwrap();
        dead_reservation(root.path(), "task", &destination, "base");
        let deleted = std::cell::RefCell::new(Vec::new());
        let report = reap_stale(
            root.path(),
            |branch| (branch == "agent/task").then(|| "base".to_string()),
            |branch, base| {
                deleted
                    .borrow_mut()
                    .push((branch.to_string(), base.to_string()));
                Ok(())
            },
        );
        assert_eq!(report.reaped, 1);
        assert_eq!(report.removed_directories, 1);
        assert_eq!(report.removed_branches, 1);
        assert!(!destination.exists());
        assert_eq!(
            deleted.into_inner(),
            vec![("agent/task".to_string(), "base".to_string())]
        );
        assert!(!slug_is_reserved(root.path(), "task"));
        // The name is reusable at once.
        assert!(matches!(
            reserve(root.path(), "task", &destination, "agent/task", "base").unwrap(),
            Reserve::Reserved(_)
        ));
    }

    #[test]
    fn a_dead_reservation_never_removes_a_checkout_or_a_moved_branch() {
        let root = main_root();
        let destination = root.path().join("pool/task");
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::write(destination.join(".git"), "gitdir: elsewhere\n").unwrap();
        dead_reservation(root.path(), "task", &destination, "base");
        let report = reap_stale(
            root.path(),
            |_| Some("base".to_string()),
            |_, _| panic!("a branch checked out by a leftover checkout is never deleted"),
        );
        assert_eq!(report.reaped, 1);
        assert_eq!(report.removed_directories, 0);
        assert_eq!(report.retained.len(), 1);
        assert!(destination.join(".git").is_file());

        let other = root.path().join("pool/other");
        dead_reservation(root.path(), "other", &other, "base");
        let report = reap_stale(
            root.path(),
            |_| Some("moved".to_string()),
            |_, _| panic!("a branch past its base is never deleted"),
        );
        assert_eq!(report.reaped, 1);
        assert_eq!(report.removed_branches, 0);
        assert_eq!(report.retained.len(), 1);
    }
}
