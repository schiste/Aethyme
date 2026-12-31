//! Exclusive advisory file locks, shared by every broker lock file.
//!
//! These are `std::fs::File::lock` locks, which on Unix are `flock(2)`: they
//! belong to the open file description, are advisory, and are released when
//! the last descriptor for that description closes. That is exactly what the
//! hand-written `libc::flock` copies this replaces relied on, so dropping the
//! guard (or the process dying) still releases the lock.

use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[path = "artifact_use.rs"]
pub(crate) mod artifact_use;
mod background_worker;
mod claim_kind;
mod decline;
mod exclusive;
mod exclusive_access;
mod foreground_claim;
mod foreground_command;
mod holder;
mod holder_describe;
mod named_locks;
mod nofollow;
mod operation_locks;
mod paths;
mod promotion;
mod queue_view;
mod queued_waiter;
mod run_directory;
mod session_lock;
mod shared;
mod ticket_file;
mod ticket_heartbeat;
mod ticket_name;
mod ticket_rank;
mod ticket_state;
mod try_claim;
mod turn;
mod verify_file;
mod wait;
mod yields;

pub(crate) use background_worker::DetachedBackgroundWorker;
use background_worker::detached_background_worker;
pub(crate) use background_worker::in_detached_background_worker;
use claim_kind::LifecycleClaimKind;
pub(crate) use claim_kind::acquire_repository_lifecycle_lock;
pub(crate) use claim_kind::open_lock_file;
pub(crate) use decline::DeclineNonblockingLifecycleClaims;
use decline::nonblocking_claims_declined;
pub(crate) use exclusive::ExclusiveFileLock;
pub(crate) use foreground_claim::ForegroundLifecycleTryClaim;
use foreground_claim::foreground_try_claim_active;
pub(crate) use foreground_command::ForegroundCommand;
pub(crate) use foreground_command::inline_session_retirement_allowed;
use holder::lifecycle_operation;
use holder::read_lifecycle_holder;
use holder::record_lifecycle_holder;
use holder_describe::describe_lifecycle_holder;
use holder_describe::live_lifecycle_holder_operation;
pub(crate) use named_locks::acquire_pr_watch_tick_lock;
pub(crate) use named_locks::open_command_metrics_lock;
pub(crate) use named_locks::open_gate_verdict_lock;
use named_locks::repository_runtime_directory;
pub(crate) use nofollow::ensure_real_directory;
use nofollow::open_existing_lock_file_nofollow;
pub(crate) use nofollow::open_lock_file_nofollow;
pub(crate) use operation_locks::try_acquire_environment_operation_lock;
pub(crate) use operation_locks::try_acquire_session_commit_lock;
use paths::repository_lifecycle_lock_path;
pub(crate) use paths::repository_runtime_lock_path;
pub(crate) use paths::try_acquire_retirement_archive_lock;
use promotion::yield_or_promote_background_lane;
use queue_view::LifecycleLivenessCache;
use queue_view::LifecycleQueueView;
use queue_view::existing_lifecycle_waiters_directory;
use queue_view::lifecycle_waiters_directory;
use queue_view::scan_lifecycle_queue;
pub(crate) use queued_waiter::lifecycle_foreground_waiting;
pub(crate) use run_directory::ensure_task_context_cache;
pub(crate) use run_directory::repository_run_directory;
pub(crate) use session_lock::SessionOperationGuard;
pub(crate) use session_lock::SessionOperationLockMode;
pub(crate) use session_lock::session_operation_guard_supported;
pub(crate) use session_lock::try_acquire_session_freshen_lock;
pub(crate) use session_lock::try_acquire_session_operation_guard;
pub(crate) use shared::SharedFileLock;
use ticket_file::LifecycleTicket;
use ticket_name::LifecycleTicketName;
use ticket_name::lifecycle_ticket_file_name;
use ticket_name::lifecycle_ticket_heartbeat;
use ticket_name::parse_lifecycle_ticket_name;
use ticket_rank::LifecycleRank;
use ticket_rank::LifecycleTicketKey;
use ticket_state::lifecycle_ticket_aged;
use ticket_state::lifecycle_ticket_has_aged;
use ticket_state::lifecycle_ticket_state;
use ticket_state::own_process_start;
pub(crate) use try_claim::try_acquire_repository_lifecycle_lock;
pub(crate) use try_claim::try_acquire_repository_lifecycle_lock_for_storage;
use turn::acquire_lifecycle_lock_in_turn;
#[cfg(unix)]
pub(crate) use turn::host_monotonic_ns;
#[cfg(not(unix))]
pub(crate) use turn::host_monotonic_ns;
use verify_file::verify_named_lock_file;
use wait::LifecycleQueueObservation;
pub(crate) use wait::acquire_repository_lifecycle_lock_with_wait;
use wait::lifecycle_poll_interval;
use yields::BackgroundYields;
use yields::background_yields_path;
use yields::clear_background_yields;
use yields::read_background_yields;
use yields::write_background_yields;

/// How long a foreground lifecycle command waits for the claim. A start on
/// Mockup (11,437 tracked files, load about 40) held it for 20-25 s, so a 10 s
/// wait failed 102 starts in one day (2026-11-05), each leaving its agent to
/// retry by hand. This covers about seven such holders queued ahead.
const LIFECYCLE_LOCK_WAIT: Duration = Duration::from_secs(180);

/// How often the waiter at the head of the queue tries the lock.
const LIFECYCLE_LOCK_POLL: Duration = Duration::from_millis(50);

/// How often a waiter with others ahead of it rescans the queue: it cannot
/// take the lock before they do, so it need not look as often.
const LIFECYCLE_QUEUED_POLL: Duration = Duration::from_millis(250);

/// When a waiting command first says so, and how often after that.
const LIFECYCLE_WAIT_NOTICE_AFTER: Duration = Duration::from_secs(5);

const LIFECYCLE_WAIT_NOTICE_EVERY: Duration = Duration::from_secs(30);

/// Directory, under `.aethyme/run`, where every command waiting for the
/// lifecycle lock keeps one ticket file for as long as it waits. The lock
/// itself stays the flock on `worktree-lifecycle.lock`; tickets only decide who
/// may try it next, so a lost or unreadable ticket can cost fairness, never
/// mutual exclusion.
const LIFECYCLE_WAITERS_DIR: &str = "lifecycle-lock-waiters";

/// How often a waiting command writes a fresh heartbeat into its ticket (and
/// re-creates the ticket if something removed it).
const LIFECYCLE_TICKET_HEARTBEAT: Duration = Duration::from_secs(2);

/// A ticket whose live process has not written a heartbeat for this long
/// (stopped, hung, or swapped out) is passed over, so it cannot hold up the
/// queue. It is not removed: the waiter takes its turn again once it beats.
const LIFECYCLE_TICKET_STALL: Duration = Duration::from_secs(10);

/// A ticket enqueued longer ago than this is removed whatever its process: no
/// command waits this long, so it was left by one that never cleaned up.
const LIFECYCLE_TICKET_MAX_AGE: Duration = Duration::from_secs(15 * 60);

/// How long one waiter trusts a ticket's liveness verdict before checking the
/// process again.
const LIFECYCLE_LIVENESS_CACHE: Duration = Duration::from_secs(1);

/// A waiter passed by this many later arrivals is aged: it then outranks every
/// later arrival whatever its budget.
const LIFECYCLE_TICKET_MAX_PASSES: usize = 3;

/// A waiter that has had no earlier arrival ahead of it for this long is aged
/// too, so deadline order cannot keep a long-budget waiter behind a steady
/// stream of short budgets until its own deadline.
const LIFECYCLE_TICKET_MAX_PASSED_FOR: Duration = Duration::from_secs(20);

/// Ticket times further ahead of this host's monotonic clock than this were
/// written before the last boot. Wide, so a heartbeat written while a slow scan
/// was reading other tickets is never mistaken for one.
const LIFECYCLE_TICKET_PRE_BOOT_SLACK: Duration = Duration::from_secs(60);

/// Directory, under `.aethyme/run`, where each background lane records since
/// when, and how many times in a row, it has yielded to queued waiters.
const LIFECYCLE_YIELDS_DIR: &str = "lifecycle-lock-yields";

/// A background lane that has yielded continuously for this long queues
/// instead of yielding again.
const BACKGROUND_YIELD_LIMIT: Duration = Duration::from_secs(60);

/// A background lane that has yielded this many times in a row queues on its
/// next attempt instead of yielding again.
const BACKGROUND_YIELD_COUNT: u32 = 5;

/// How long a promoted background lane waits in the queue before it gives up
/// for this pass (never past an active command Git deadline).
const BACKGROUND_PROMOTED_WAIT: Duration = Duration::from_secs(30);

/// The promoted wait while this process holds the GC lock: short enough that
/// a foreground command waiting for the GC lock (`broker start` at the
/// checkout limit, `gc apply`, 30 s) is never outwaited by it.
const BACKGROUND_PROMOTED_WAIT_UNDER_GC_LOCK: Duration = Duration::from_secs(3);

/// Orders tickets one process creates within the same clock tick.
static LIFECYCLE_TICKET_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LifecycleTicketState {
    Live,
    /// Its process lives but stopped writing heartbeats.
    Stalled,
    /// Its process is gone, the PID now names another process, it predates
    /// this boot, or it is older than any wait.
    Dead,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_catch_up_of_one_session_waits_instead_of_taking_the_lock() {
        let repository = tempfile::tempdir().unwrap();
        let first = try_acquire_session_freshen_lock(repository.path(), 7)
            .unwrap()
            .expect("the first invocation takes the lock");
        assert!(
            try_acquire_session_freshen_lock(repository.path(), 7)
                .unwrap()
                .is_none(),
            "a concurrent catch-up of the same session must not run beside the first"
        );
        assert!(
            try_acquire_session_freshen_lock(repository.path(), 8)
                .unwrap()
                .is_some(),
            "another session is independent"
        );
        drop(first);
        assert!(
            try_acquire_session_freshen_lock(repository.path(), 7)
                .unwrap()
                .is_some(),
            "the lock is released when the first catch-up ends"
        );
    }

    #[test]
    fn try_lifecycle_claim_returns_none_without_waiting_when_busy() {
        let repository = tempfile::tempdir().unwrap();
        let held = acquire_repository_lifecycle_lock(repository.path()).unwrap();
        assert!(
            try_acquire_repository_lifecycle_lock(repository.path(), "test_lane")
                .unwrap()
                .is_none()
        );
        drop(held);
        assert!(
            try_acquire_repository_lifecycle_lock(repository.path(), "test_lane")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn session_operation_guards_are_scoped_to_one_session() {
        let repository = tempfile::tempdir().unwrap();
        let shared = try_acquire_session_operation_guard(
            repository.path(),
            41,
            SessionOperationLockMode::Shared,
        )
        .unwrap()
        .expect("first session operation should be admitted");
        assert!(
            try_acquire_session_operation_guard(
                repository.path(),
                41,
                SessionOperationLockMode::Exclusive,
            )
            .unwrap()
            .is_none(),
            "retirement must wait while an operation is admitted"
        );
        let unrelated = try_acquire_session_operation_guard(
            repository.path(),
            42,
            SessionOperationLockMode::Exclusive,
        )
        .unwrap();
        assert!(unrelated.is_some(), "another session stays independent");
        drop(unrelated);
        drop(shared);
        assert!(
            try_acquire_session_operation_guard(
                repository.path(),
                41,
                SessionOperationLockMode::Exclusive,
            )
            .unwrap()
            .is_some(),
            "exclusive retirement can proceed after the operation ends"
        );
    }

    #[cfg(unix)]
    #[test]
    fn child_does_not_extend_shared_session_operation_after_parent_exits() {
        let repository = tempfile::tempdir().unwrap();
        let shared = try_acquire_session_operation_guard(
            repository.path(),
            41,
            SessionOperationLockMode::Shared,
        )
        .unwrap()
        .expect("operation should be admitted");
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "printf ready; read _"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn child behind a readiness barrier");
        let mut ready = [0_u8; 5];
        std::io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut ready)
            .expect("child reaches its read barrier");
        assert_eq!(&ready, b"ready");

        // Session guards stay close-on-exec. Child lifetime is covered by the
        // operation's durable artifact/gate/journal witnesses, not by leaking
        // the lock into unrelated long-lived helpers.
        drop(shared);
        // Another test thread's fork can hold the description open until its
        // exec closes it, so this claim may miss briefly. The child above stays
        // alive throughout, so one that had inherited the lock never lets go.
        let deadline = Instant::now() + Duration::from_secs(30);
        let exclusive = loop {
            let attempt = try_acquire_session_operation_guard(
                repository.path(),
                41,
                SessionOperationLockMode::Exclusive,
            )
            .unwrap();
            if attempt.is_some() || Instant::now() >= deadline {
                break attempt;
            }
            thread::sleep(Duration::from_millis(5));
        };
        assert!(exclusive.is_some());
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), b"done\n")
            .expect("release child barrier");
        child.wait().expect("wait for lock-holding child");
    }

    #[test]
    fn pr_watch_claim_excludes_another_tick_and_releases_on_drop() {
        let repository = tempfile::tempdir().unwrap();
        let claim = acquire_pr_watch_tick_lock(repository.path()).unwrap();
        let error = acquire_pr_watch_tick_lock(repository.path()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        // Checkout lifecycle and watch polling must remain independent.
        let lifecycle = acquire_repository_lifecycle_lock(repository.path()).unwrap();
        drop(lifecycle);
        drop(claim);
        let resumed = acquire_pr_watch_tick_lock(repository.path()).unwrap();
        assert!(
            repository
                .path()
                .join(".aethyme/run/pr-watch-tick.lock")
                .is_file()
        );
        drop(resumed);
    }

    #[cfg(unix)]
    #[test]
    fn pr_watch_claim_refuses_redirected_runtime_and_lock_paths() {
        let repository = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(repository.path().join(".aethyme")).unwrap();
        let run = repository.path().join(".aethyme/run");
        std::os::unix::fs::symlink(outside.path(), &run).unwrap();
        assert!(acquire_pr_watch_tick_lock(repository.path()).is_err());
        assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
        std::fs::remove_file(&run).unwrap();
        std::fs::create_dir(&run).unwrap();
        let target = outside.path().join("target");
        std::fs::write(&target, b"preserve").unwrap();
        let path = run.join("pr-watch-tick.lock");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(acquire_pr_watch_tick_lock(repository.path()).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"preserve");
        std::fs::remove_file(&path).unwrap();
        std::fs::hard_link(&target, &path).unwrap();
        assert!(acquire_pr_watch_tick_lock(repository.path()).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"preserve");
    }

    fn lifecycle_claim_contends_in_order(first: &str, second: &str) {
        let repository = tempfile::tempdir().unwrap();
        let repository_root = repository.path().canonicalize().unwrap();
        let checkout = repository_root.join("linked-worktree");
        std::fs::create_dir(&checkout).unwrap();
        let primary_alias = repository_root.join(".");
        let held_by_first = acquire_repository_lifecycle_lock(&repository_root)
            .unwrap_or_else(|error| panic!("{first} claim failed: {error}"));
        let lock_path = repository_lifecycle_lock_path(&primary_alias).unwrap();
        assert!(
            lock_path.starts_with(repository_root.join(".aethyme/run")),
            "the persistent claim must be rooted in primary repository state"
        );
        assert!(
            !lock_path.starts_with(&checkout),
            "removing a linked checkout must not remove the repository claim"
        );
        let second_file = open_lock_file_nofollow(&lock_path).unwrap();
        assert!(
            matches!(
                second_file.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ),
            "{second} must wait while {first} holds the repository lifecycle claim"
        );
        assert!(lock_path.exists(), "the lock file must remain persistent");

        drop(held_by_first);
        second_file.try_lock().unwrap_or_else(|error| {
            panic!("{second} did not acquire after {first} released: {error}")
        });
    }

    #[test]
    fn a_held_lock_excludes_another_open_until_it_drops() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("broker.lock");
        let held = ExclusiveFileLock::acquire(open_lock_file(&path).unwrap()).unwrap();

        // A second open file description contends, as another process would.
        let contender = open_lock_file(&path).unwrap();
        assert!(matches!(
            contender.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(held);
        contender
            .try_lock()
            .expect("the lock is free once the guard drops");
    }

    #[test]
    fn a_holder_written_into_a_held_lock_is_readable_by_a_waiter() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("owner.lock");
        std::fs::write(&path, b"a much longer previous holder line").unwrap();
        let held = ExclusiveFileLock::acquire(open_lock_file(&path).unwrap()).unwrap();
        held.record_holder("s812 since=1").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "s812 since=1");
    }

    #[test]
    fn opening_a_lock_file_keeps_its_contents() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("slot.lock");
        std::fs::write(&path, b"holder").unwrap();
        let _lock = ExclusiveFileLock::acquire(open_lock_file(&path).unwrap()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"holder");
    }

    #[test]
    fn a_foreground_claim_outlasts_a_holder_past_the_old_ten_second_wait() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let held = acquire_repository_lifecycle_lock(&root).unwrap();
        let release = thread::spawn(move || {
            thread::sleep(Duration::from_secs(11));
            drop(held);
        });
        let started = Instant::now();
        acquire_repository_lifecycle_lock(&root).unwrap();
        assert!(started.elapsed() >= Duration::from_secs(10));
        release.join().unwrap();
    }

    #[test]
    fn a_foreground_claim_never_waits_past_the_commands_git_deadline() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let _held = acquire_repository_lifecycle_lock(&root).unwrap();
        let started = Instant::now();
        let error = crate::git::with_git_deadline(Duration::from_millis(200), || {
            acquire_repository_lifecycle_lock(&root)
        })
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_refusal_names_the_holder_how_long_it_held_and_that_it_runs() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let _held = acquire_repository_lifecycle_lock(&root).unwrap();
        let message =
            acquire_repository_lifecycle_lock_with_wait(&root, Duration::from_millis(100))
                .err()
                .unwrap()
                .to_string();
        assert!(
            message.contains(&format!("pid {} (", std::process::id()))
                && message.contains("has held it for")
                && message.contains("is running")
                && message.contains("retry this command"),
            "{message}"
        );
    }

    #[test]
    fn a_refusal_does_not_blame_an_exited_or_unrecorded_holder() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let path = repository_lifecycle_lock_path(&root).unwrap();
        // Held by something that recorded nothing, as an older binary does.
        let held = ExclusiveFileLock::acquire(open_lock_file_nofollow(&path).unwrap()).unwrap();
        let refusal = || {
            acquire_repository_lifecycle_lock_with_wait(&root, Duration::from_millis(100))
                .err()
                .unwrap()
                .to_string()
        };
        let message = refusal();
        assert!(message.contains("did not record itself"), "{message}");

        let mut exited = std::process::Command::new("true").spawn().unwrap();
        let pid = exited.id();
        exited.wait().unwrap();
        held.record_holder(&format!("pid={pid} since_ms=1 operation=broker start"))
            .unwrap();
        let message = refusal();
        assert!(
            message.contains(&format!("pid {pid}, has exited")) && message.contains("unidentified"),
            "{message}"
        );
    }

    fn lifecycle_tickets(root: &Path) -> Vec<String> {
        let directory = root.join(".aethyme/run").join(LIFECYCLE_WAITERS_DIR);
        let mut names: Vec<String> = std::fs::read_dir(directory)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn wait_for_tickets(root: &Path, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while lifecycle_tickets(root).len() < count {
            assert!(Instant::now() < deadline, "waiters never queued");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn queued_waiters_take_the_lock_in_the_order_they_queued() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let held = acquire_repository_lifecycle_lock(&root).unwrap();
        let (order_tx, order_rx) = std::sync::mpsc::channel();
        let mut waiters = Vec::new();
        for (index, label) in ["first", "second", "third"].into_iter().enumerate() {
            let waiter_root = root.clone();
            let order_tx = order_tx.clone();
            waiters.push(thread::spawn(move || {
                let claim = acquire_repository_lifecycle_lock(&waiter_root).unwrap();
                order_tx.send(label).unwrap();
                thread::sleep(Duration::from_millis(100));
                drop(claim);
            }));
            // Each waiter queues before the next one starts.
            wait_for_tickets(&root, index + 1);
        }
        drop(held);
        for waiter in waiters {
            waiter.join().unwrap();
        }
        let order: Vec<_> = order_rx.try_iter().collect();
        assert_eq!(order, ["first", "second", "third"]);
        assert!(
            lifecycle_tickets(&root).is_empty(),
            "every waiter leaves the queue once it holds the lock"
        );
    }

    #[test]
    fn a_dead_waiters_ticket_is_skipped_and_removed() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let mut exited = std::process::Command::new("true").spawn().unwrap();
        let pid = exited.id();
        exited.wait().unwrap();
        // Queued long before this command, by a process that has exited.
        let dead = directory.join(format!("1.1.{pid}.0.0"));
        std::fs::write(&dead, b"").unwrap();
        let started = Instant::now();
        let claim =
            acquire_repository_lifecycle_lock_with_wait(&root, Duration::from_secs(5)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!dead.exists(), "a dead waiter's ticket is reaped");
        drop(claim);
    }

    #[test]
    fn a_ticket_whose_pid_now_names_another_process_is_reaped() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let mut live = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = live.id();
        let Some(start) = crate::gates::process_start_time(pid as i32) else {
            // This platform cannot tell a reused PID; nothing to prove here.
            live.kill().ok();
            live.wait().ok();
            return;
        };
        // The ticket names the PID with another start time: a reused PID.
        let now = host_monotonic_ns();
        let reused = directory.join(format!("{now}.{now}.{pid}.{}.0", start.wrapping_add(1)));
        std::fs::write(&reused, format!("heartbeat={now}")).unwrap();
        let view = scan_lifecycle_queue(
            &directory,
            Some(LifecycleRank::fresh(LifecycleTicketKey {
                deadline_ns: u128::MAX,
                enqueue_ns: u128::MAX,
                pid: std::process::id(),
                sequence: 0,
            })),
            None,
        );
        assert_eq!(view, LifecycleQueueView::default());
        assert!(!reused.exists());
        live.kill().ok();
        live.wait().ok();
    }

    #[test]
    fn a_live_waiter_that_stopped_refreshing_its_ticket_is_passed_over_not_removed() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let mut live = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = live.id();
        let start = crate::gates::process_start_time(pid as i32).unwrap_or(0);
        // Queued a minute ago and silent since; its process is still alive.
        let now = host_monotonic_ns();
        let then = now.saturating_sub(Duration::from_secs(60).as_nanos());
        let stalled = directory.join(format!("{then}.{then}.{pid}.{start}.0"));
        std::fs::write(&stalled, format!("heartbeat={then}")).unwrap();
        let claim =
            acquire_repository_lifecycle_lock_with_wait(&root, Duration::from_secs(5)).unwrap();
        assert!(stalled.exists(), "a live process's ticket is never removed");
        drop(claim);
        live.kill().ok();
        live.wait().ok();
    }

    /// A background claim remembers its lane and the source line that
    /// asked for it, which a long hold reports as its holder.
    #[test]
    fn a_background_claim_records_its_lane_and_the_line_that_asked() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let line = line!() + 1;
        let claim = try_acquire_repository_lifecycle_lock(&root, "test_lane")
            .unwrap()
            .unwrap();
        let (lane, location) = claim.lifecycle_holder.unwrap();
        assert_eq!(lane, "test_lane");
        assert!(location.file().ends_with("file_lock.rs"), "{location}");
        assert_eq!(location.line(), line);
        // A short hold names nobody.
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            drop(claim);
        }
        assert!(
            !recorder
                .attachments()
                .contains_key("lifecycle_lock_background_long_holders")
        );
    }

    #[test]
    fn a_queued_waiter_reads_as_foreground_waiting() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        assert!(!lifecycle_foreground_waiting(&root));
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let ticket =
            LifecycleTicket::create(directory, far_deadline_key(), own_process_start()).unwrap();
        assert!(lifecycle_foreground_waiting(&root));
        drop(ticket);
        assert!(!lifecycle_foreground_waiting(&root));
    }

    #[test]
    fn a_nonblocking_claim_yields_to_a_queued_foreground_waiter() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let ticket =
            LifecycleTicket::create(directory, far_deadline_key(), own_process_start()).unwrap();
        assert!(
            try_acquire_repository_lifecycle_lock(&root, "test_lane")
                .unwrap()
                .is_none(),
            "background maintenance must not take the free lock from a queued waiter"
        );
        {
            let _foreground = ForegroundLifecycleTryClaim::enter();
            let claim = try_acquire_repository_lifecycle_lock(&root, "test_lane").unwrap();
            assert!(claim.is_some(), "a foreground try-claim does not yield");
        }
        drop(ticket);
        assert!(
            try_acquire_repository_lifecycle_lock(&root, "test_lane")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_timeout_records_its_wait_and_names_the_queue() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let held = acquire_repository_lifecycle_lock(&root).unwrap();
        let queued_root = root.clone();
        // Queued first with the earlier deadline, so it stays ahead of the
        // claim below until it gives up after one second.
        let queued = thread::spawn(move || {
            let outcome =
                acquire_repository_lifecycle_lock_with_wait(&queued_root, Duration::from_secs(1));
            assert!(outcome.is_err(), "the lock stays held past its budget");
        });
        wait_for_tickets(&root, 1);

        let recorder = crate::phase_telemetry::Recorder::default();
        let error = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            acquire_repository_lifecycle_lock_with_wait(&root, Duration::from_millis(1500))
                .unwrap_err()
        };
        drop(held);
        queued.join().unwrap();

        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        let message = error.to_string();
        assert!(
            message.contains("0 other command(s) are waiting for it, 0 of them ahead of this one")
                && message.contains("(1 ahead when it queued)")
                && message.contains(&format!("pid {} (", std::process::id()))
                && message.contains("retry this command"),
            "{message}"
        );
        let (millis, counts) = recorder.totals();
        assert_eq!(counts.get("lifecycle_lock_wait"), Some(&1));
        assert!(
            millis
                .get("lifecycle_lock_wait")
                .is_some_and(|ms| *ms >= 1400)
        );
        assert!(!counts.contains_key("lifecycle_lock_held"));
        let attached = &recorder.attachments()["lifecycle_lock"];
        assert_eq!(attached["outcome"], "timeout");
        assert_eq!(attached["claim"], "foreground");
        assert_eq!(attached["queue_position_at_enqueue"], 1);
        assert_eq!(attached["queue_length_at_enqueue"], 1);
        assert_eq!(attached["queued"], true);
        assert!(attached["wait_ms"].as_u64().is_some_and(|ms| ms >= 1400));
        assert!(attached["waited_behind"].is_string());
        assert!(
            lifecycle_tickets(&root).is_empty(),
            "a waiter that gave up leaves the queue"
        );
    }

    #[test]
    fn an_acquired_claim_records_its_wait_and_its_hold() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            let claim = acquire_repository_lifecycle_lock(&root).unwrap();
            thread::sleep(Duration::from_millis(30));
            drop(claim);
        }
        let (millis, counts) = recorder.totals();
        assert_eq!(counts.get("lifecycle_lock_wait"), Some(&1));
        assert_eq!(counts.get("lifecycle_lock_held"), Some(&1));
        assert!(
            millis
                .get("lifecycle_lock_held")
                .is_some_and(|ms| *ms >= 30)
        );
        let attached = &recorder.attachments()["lifecycle_lock"];
        assert_eq!(attached["outcome"], "acquired");
        assert_eq!(attached["queue_position_at_enqueue"], 0);
        assert!(attached["held_ms"].as_u64().is_some_and(|ms| ms >= 30));
        // The release clears the holder record before unlocking.
        let path = repository_lifecycle_lock_path(&root).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "");
    }

    #[test]
    fn a_holder_record_names_its_kind_and_session_for_the_refusal() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let path = repository_lifecycle_lock_path(&root).unwrap();
        let held = ExclusiveFileLock::acquire(open_lock_file_nofollow(&path).unwrap()).unwrap();
        held.record_holder(&format!(
            "pid={} since_ms=1 kind=foreground session=2184 operation=broker finish",
            std::process::id()
        ))
        .unwrap();
        let message =
            acquire_repository_lifecycle_lock_with_wait(&root, Duration::from_millis(100))
                .unwrap_err()
                .to_string();
        assert!(
            message.contains("(broker finish, session 2184, foreground) has held it for"),
            "{message}"
        );
        drop(held);
    }

    /// A live ticket for this process that sorts behind any claim made in
    /// the next three minutes.
    fn far_deadline_key() -> LifecycleTicketKey {
        let now = host_monotonic_ns();
        LifecycleTicketKey {
            deadline_ns: now + Duration::from_secs(180).as_nanos(),
            enqueue_ns: now,
            pid: std::process::id(),
            sequence: u64::MAX - LIFECYCLE_TICKET_SEQUENCE.fetch_add(1, Ordering::Relaxed),
        }
    }

    #[test]
    fn a_short_budget_waiter_is_served_before_an_earlier_long_one() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let held = acquire_repository_lifecycle_lock(&root).unwrap();
        let (order_tx, order_rx) = std::sync::mpsc::channel();
        let long_root = root.clone();
        let long_tx = order_tx.clone();
        // Queued first, with the full three-minute budget a start has.
        let long = thread::spawn(move || {
            let claim = acquire_repository_lifecycle_lock(&long_root).unwrap();
            long_tx.send("long").unwrap();
            drop(claim);
        });
        wait_for_tickets(&root, 1);
        // Queued second, with the ten-second budget gate admission has.
        let short_root = root.clone();
        let short = thread::spawn(move || {
            let claim =
                acquire_repository_lifecycle_lock_with_wait(&short_root, Duration::from_secs(10))
                    .unwrap();
            order_tx.send("short").unwrap();
            thread::sleep(Duration::from_millis(100));
            drop(claim);
        });
        wait_for_tickets(&root, 2);
        drop(held);
        long.join().unwrap();
        short.join().unwrap();
        let order: Vec<_> = order_rx.try_iter().collect();
        assert_eq!(order, ["short", "long"]);
    }

    #[test]
    fn a_waiter_near_its_deadline_outranks_newer_arrivals_with_longer_budgets() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        // A waiter with five seconds left.
        let now = host_monotonic_ns();
        let waiting = LifecycleTicket::create(
            directory.clone(),
            LifecycleTicketKey {
                deadline_ns: now + Duration::from_secs(5).as_nanos(),
                enqueue_ns: now.saturating_sub(Duration::from_secs(170).as_nanos()),
                pid: std::process::id(),
                sequence: 0,
            },
            own_process_start(),
        )
        .unwrap();
        let arrival = |budget: Duration| {
            let at = host_monotonic_ns();
            LifecycleTicketKey {
                deadline_ns: at + budget.as_nanos(),
                enqueue_ns: at,
                pid: std::process::id(),
                sequence: u64::MAX,
            }
        };
        // Any newer arrival whose budget is at least the time it has left
        // queues behind it, however short that budget is.
        for budget in [Duration::from_secs(5), Duration::from_secs(10)] {
            let view = scan_lifecycle_queue(
                &directory,
                Some(LifecycleRank::fresh(arrival(budget))),
                None,
            );
            assert_eq!(view.ahead, 1, "{budget:?}");
        }
        // Only a budget shorter than its remaining time goes first.
        let view = scan_lifecycle_queue(
            &directory,
            Some(LifecycleRank::fresh(arrival(Duration::from_millis(100)))),
            None,
        );
        assert_eq!(view.ahead, 0);
        drop(waiting);
    }

    #[test]
    fn a_foreground_command_defers_session_retirement_to_the_detached_worker() {
        assert!(inline_session_retirement_allowed(), "library callers judge");
        let foreground = ForegroundCommand::enter();
        assert!(
            !inline_session_retirement_allowed(),
            "a CLI command only records due sessions"
        );
        {
            let _detached = DetachedBackgroundWorker::enter();
            assert!(
                inline_session_retirement_allowed(),
                "the detached worker is dispatched through the CLI and judges"
            );
        }
        assert!(!inline_session_retirement_allowed());
        drop(foreground);
        assert!(inline_session_retirement_allowed());
    }

    #[test]
    fn a_background_lane_queues_after_five_consecutive_yields() {
        let _detached = DetachedBackgroundWorker::enter();
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        // A foreground waiter that never leaves: the queue is never empty.
        let foreground =
            LifecycleTicket::create(directory, far_deadline_key(), own_process_start()).unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        for attempt in 1..=BACKGROUND_YIELD_COUNT {
            assert!(
                try_acquire_repository_lifecycle_lock(&root, "test_lane")
                    .unwrap()
                    .is_none(),
                "attempt {attempt} yields"
            );
            assert_eq!(
                recorder.attachments()["lifecycle_lock_background"]["consecutive_yields"],
                attempt
            );
        }
        let started = Instant::now();
        let claim = try_acquire_repository_lifecycle_lock(&root, "test_lane").unwrap();
        assert!(claim.is_some(), "the promoted lane takes its turn");
        assert!(started.elapsed() < BACKGROUND_PROMOTED_WAIT);
        let attached = &recorder.attachments()["lifecycle_lock_background"];
        assert_eq!(attached["outcome"], "promoted_acquired");
        assert_eq!(attached["consecutive_yields"], BACKGROUND_YIELD_COUNT);
        let (_, counts) = recorder.totals();
        assert_eq!(counts.get("lifecycle_lock_promoted_wait"), Some(&1));
        assert_eq!(
            counts.get("lifecycle_lock_yielded_to_waiter"),
            Some(&u64::from(BACKGROUND_YIELD_COUNT))
        );
        drop(claim);
        // The run of yields starts over after the promotion.
        assert!(
            try_acquire_repository_lifecycle_lock(&root, "test_lane")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            recorder.attachments()["lifecycle_lock_background"]["consecutive_yields"],
            1
        );
        drop(foreground);
    }

    #[test]
    fn a_background_lane_queues_after_a_minute_of_yielding() {
        let _detached = DetachedBackgroundWorker::enter();
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let foreground =
            LifecycleTicket::create(directory, far_deadline_key(), own_process_start()).unwrap();
        let record = background_yields_path(&root, "test_lane", true).unwrap();
        // The clock counts from boot, so a CI machine younger than the limit has
        // no such past instant yet: wait until it does.
        let yielded = BACKGROUND_YIELD_LIMIT + Duration::from_secs(1);
        let since_ns = loop {
            if let Some(since_ns) = host_monotonic_ns().checked_sub(yielded.as_nanos()) {
                break since_ns;
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        write_background_yields(&record, BackgroundYields { since_ns, count: 1 });
        let claim = try_acquire_repository_lifecycle_lock(&root, "test_lane").unwrap();
        assert!(claim.is_some(), "a minute of yielding promotes the lane");
        assert!(!record.exists(), "the promotion ends the run of yields");
        drop(claim);
        drop(foreground);
    }

    #[test]
    fn an_inline_lane_never_waits_and_leaves_promotion_to_the_detached_worker() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let foreground =
            LifecycleTicket::create(directory, far_deadline_key(), own_process_start()).unwrap();
        // The lane is already due: five yields in a row.
        let record = background_yields_path(&root, "test_lane", true).unwrap();
        write_background_yields(
            &record,
            BackgroundYields {
                since_ns: host_monotonic_ns(),
                count: BACKGROUND_YIELD_COUNT,
            },
        );
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let started = Instant::now();
        assert!(
            try_acquire_repository_lifecycle_lock(&root, "test_lane")
                .unwrap()
                .is_none(),
            "inline, a due lane still only yields"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "inline never waits"
        );
        let attached = &recorder.attachments()["lifecycle_lock_background"];
        assert_eq!(attached["context"], "inline");
        assert_eq!(attached["outcome"], "yielded");
        assert_eq!(attached["promotion_deferred_to_detached_worker"], true);
        assert_eq!(attached["consecutive_yields"], BACKGROUND_YIELD_COUNT + 1);
        let (_, counts) = recorder.totals();
        assert!(!counts.contains_key("lifecycle_lock_promoted_wait"));

        // The streak carries over: the next detached pass promotes at once.
        let _detached = DetachedBackgroundWorker::enter();
        let claim = try_acquire_repository_lifecycle_lock(&root, "test_lane").unwrap();
        assert!(claim.is_some());
        let attached = &recorder.attachments()["lifecycle_lock_background"];
        assert_eq!(attached["context"], "detached");
        assert_eq!(attached["outcome"], "promoted_acquired");
        assert_eq!(attached["promoted_capped_gc_lock"], false);
        drop(claim);
        drop(foreground);
    }

    #[test]
    fn a_promoted_wait_under_the_gc_lock_is_capped_below_the_foreground_gc_wait() {
        // A `start` at the checkout limit waits this long for the GC lock; a
        // background wait made while holding it must end well before.
        assert!(BACKGROUND_PROMOTED_WAIT_UNDER_GC_LOCK < crate::gc::GC_LOCK_FOREGROUND_WAIT / 2);
        let _detached = DetachedBackgroundWorker::enter();
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        // The lifecycle lock stays held throughout, so the promoted lane can
        // only time out; taken before any ticket exists.
        let held = acquire_repository_lifecycle_lock(&root).unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let foreground =
            LifecycleTicket::create(directory, far_deadline_key(), own_process_start()).unwrap();
        let record = background_yields_path(&root, "test_lane", true).unwrap();
        write_background_yields(
            &record,
            BackgroundYields {
                since_ns: host_monotonic_ns(),
                count: BACKGROUND_YIELD_COUNT,
            },
        );
        let gc_lock = crate::gc::GcLock::acquire(&root).unwrap();
        assert!(crate::gc::this_process_holds_gc_lock());
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let started = Instant::now();
        let claim = try_acquire_repository_lifecycle_lock(&root, "test_lane").unwrap();
        let waited = started.elapsed();
        assert!(claim.is_none(), "the held lifecycle lock never came free");
        assert!(
            waited >= BACKGROUND_PROMOTED_WAIT_UNDER_GC_LOCK - Duration::from_millis(100)
                && waited < BACKGROUND_PROMOTED_WAIT_UNDER_GC_LOCK + Duration::from_secs(2),
            "{waited:?}"
        );
        let attached = &recorder.attachments()["lifecycle_lock_background"];
        assert_eq!(attached["promoted_capped_gc_lock"], true);
        assert_eq!(attached["outcome"], "promoted_timeout");
        drop(gc_lock);
        assert!(!crate::gc::this_process_holds_gc_lock());
        drop(foreground);
        drop(held);
    }

    #[test]
    fn a_long_waiter_ages_and_acquires_under_a_stream_of_short_budgets() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let held = acquire_repository_lifecycle_lock(&root).unwrap();
        let (order_tx, order_rx) = std::sync::mpsc::channel();
        let long_root = root.clone();
        let long_tx = order_tx.clone();
        let long = thread::spawn(move || {
            let claim = acquire_repository_lifecycle_lock(&long_root).unwrap();
            long_tx.send("long").unwrap();
            drop(claim);
        });
        wait_for_tickets(&root, 1);
        // A continuous stream of 10 s budgets, each holding the lock 400 ms:
        // by deadline alone every one of them would go first.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let producer_stop = stop.clone();
        let producer_root = root.clone();
        let producer = thread::spawn(move || {
            let mut shorts = Vec::new();
            while !producer_stop.load(Ordering::SeqCst) {
                let root = producer_root.clone();
                let order_tx = order_tx.clone();
                shorts.push(thread::spawn(move || {
                    if let Ok(claim) =
                        acquire_repository_lifecycle_lock_with_wait(&root, Duration::from_secs(10))
                    {
                        order_tx.send("short").ok();
                        thread::sleep(Duration::from_millis(400));
                        drop(claim);
                    }
                }));
                thread::sleep(Duration::from_millis(150));
            }
            for short in shorts {
                short.join().unwrap();
            }
        });
        // Let a few short arrivals queue ahead, then free the lock.
        wait_for_tickets(&root, 3);
        let released = Instant::now();
        drop(held);
        let mut served_before_long = 0;
        loop {
            match order_rx.recv_timeout(Duration::from_secs(60)).unwrap() {
                "long" => break,
                _ => served_before_long += 1,
            }
        }
        let waited = released.elapsed();
        stop.store(true, Ordering::SeqCst);
        long.join().unwrap();
        producer.join().unwrap();
        assert!(
            served_before_long <= LIFECYCLE_TICKET_MAX_PASSES
                || waited <= LIFECYCLE_TICKET_MAX_PASSED_FOR + Duration::from_secs(5),
            "served {served_before_long} short claims first over {waited:?}"
        );
        assert!(
            waited <= LIFECYCLE_TICKET_MAX_PASSED_FOR + Duration::from_secs(5),
            "{waited:?}"
        );
    }

    #[test]
    fn an_aged_ticket_outranks_every_later_arrival_and_the_order_stays_total() {
        let at = |enqueue_s: u64, budget_s: u64, aged: bool| LifecycleRank {
            key: LifecycleTicketKey {
                deadline_ns: Duration::from_secs(enqueue_s + budget_s).as_nanos(),
                enqueue_ns: Duration::from_secs(enqueue_s).as_nanos(),
                pid: 1,
                sequence: enqueue_s,
            },
            aged,
        };
        let long = at(100, 180, false);
        let short = at(110, 10, false);
        assert!(short < long, "unaged: earliest deadline first");
        let long_aged = at(100, 180, true);
        assert!(
            long_aged < short,
            "aged: ahead of a later arrival whatever its budget"
        );
        assert!(long_aged < at(101, 1, false));
        // Among aged tickets, the earlier arrival goes first.
        assert!(at(90, 300, true) < long_aged);
        // A total order: sorting is stable and consistent in any input order.
        let mut ranks = vec![short, long_aged, at(90, 300, true), long, at(101, 1, false)];
        ranks.sort();
        let mut reversed = ranks.clone();
        reversed.reverse();
        reversed.sort();
        assert_eq!(ranks, reversed);
        assert_eq!(ranks[0], at(90, 300, true));
        assert_eq!(ranks[1], long_aged);
    }

    #[test]
    fn a_waiter_ages_after_three_passes_or_twenty_seconds() {
        let second = Duration::from_secs(1).as_nanos();
        let now = 1_000 * second;
        assert!(!lifecycle_ticket_has_aged(2, None, now));
        assert!(lifecycle_ticket_has_aged(
            LIFECYCLE_TICKET_MAX_PASSES,
            None,
            now
        ));
        assert!(!lifecycle_ticket_has_aged(0, Some(now - 19 * second), now));
        assert!(lifecycle_ticket_has_aged(0, Some(now - 20 * second), now));
        // The owner publishes the flag, and others rank by it.
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let mut ticket =
            LifecycleTicket::create(directory, far_deadline_key(), own_process_start()).unwrap();
        let view = LifecycleQueueView {
            later_ahead: vec!["a".into(), "b".into(), "c".into()],
            ..LifecycleQueueView::default()
        };
        ticket.observe(&view);
        assert!(ticket.aged);
        assert!(lifecycle_ticket_aged(
            &std::fs::read_to_string(&ticket.path).unwrap()
        ));
        drop(ticket);
    }

    #[test]
    fn a_heartbeat_written_during_a_slow_scan_is_not_mistaken_for_a_pre_boot_ticket() {
        let now = host_monotonic_ns();
        let name = LifecycleTicketName {
            key: LifecycleTicketKey {
                deadline_ns: now + Duration::from_secs(180).as_nanos(),
                enqueue_ns: now,
                pid: std::process::id(),
                sequence: 0,
            },
            process_start: 0,
        };
        // A heartbeat 30 s past the clock reading the scan took earlier.
        let later = now + Duration::from_secs(30).as_nanos();
        assert_eq!(
            lifecycle_ticket_state(&name, Some(later), now),
            LifecycleTicketState::Live
        );
        // Far ahead of the clock means written before the last boot.
        let pre_boot = LifecycleTicketName {
            key: LifecycleTicketKey {
                enqueue_ns: now + Duration::from_secs(120).as_nanos(),
                ..name.key
            },
            process_start: 0,
        };
        assert_eq!(
            lifecycle_ticket_state(&pre_boot, None, now),
            LifecycleTicketState::Dead
        );
    }

    #[test]
    fn a_waiter_puts_back_a_ticket_someone_removed() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let mut ticket =
            LifecycleTicket::create(directory, far_deadline_key(), own_process_start()).unwrap();
        let path = ticket.path.clone();
        std::fs::remove_file(&path).unwrap();
        ticket.refreshed = Instant::now() - LIFECYCLE_TICKET_HEARTBEAT;
        ticket.heartbeat();
        assert!(path.exists(), "the ticket is back under its own name");
        let heartbeat = lifecycle_ticket_heartbeat(&std::fs::read_to_string(&path).unwrap());
        assert!(heartbeat.is_some());
        drop(ticket);
        assert!(!path.exists());
    }

    #[test]
    fn a_ticket_with_an_old_modification_time_but_a_fresh_heartbeat_stays_live() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let ticket =
            LifecycleTicket::create(directory.clone(), far_deadline_key(), own_process_start())
                .unwrap();
        // The wall clock jumped: the file now looks an hour old.
        std::fs::File::options()
            .write(true)
            .open(&ticket.path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        let view = scan_lifecycle_queue(&directory, None, None);
        assert_eq!(view.live, 1);
        assert!(ticket.path.exists());
        drop(ticket);
    }

    #[test]
    fn a_waiter_reuses_a_liveness_verdict_for_a_second_and_then_rechecks() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path().canonicalize().unwrap();
        let directory = lifecycle_waiters_directory(&root).unwrap();
        let ticket =
            LifecycleTicket::create(directory.clone(), far_deadline_key(), own_process_start())
                .unwrap();
        let mut cache = LifecycleLivenessCache::default();
        assert_eq!(
            scan_lifecycle_queue(&directory, None, Some(&mut cache)).live,
            1
        );
        // The waiter falls silent; within the cache window the verdict holds.
        let silent = host_monotonic_ns().saturating_sub(Duration::from_secs(60).as_nanos());
        std::fs::write(&ticket.path, format!("heartbeat={silent:039}\n")).unwrap();
        assert_eq!(
            scan_lifecycle_queue(&directory, None, Some(&mut cache)).live,
            1
        );
        // Once the verdict expires the ticket is judged again: stalled.
        for (_, _, checked) in cache.verdicts.values_mut() {
            *checked -= LIFECYCLE_LIVENESS_CACHE;
        }
        assert_eq!(
            scan_lifecycle_queue(&directory, None, Some(&mut cache)).live,
            0
        );
        assert!(ticket.path.exists(), "a stalled live waiter is not removed");
        drop(ticket);
    }

    #[test]
    fn only_the_head_of_the_queue_polls_quickly() {
        assert_eq!(lifecycle_poll_interval(0), LIFECYCLE_LOCK_POLL);
        assert_eq!(lifecycle_poll_interval(1), LIFECYCLE_QUEUED_POLL);
        assert!(LIFECYCLE_QUEUED_POLL >= Duration::from_millis(250));
    }

    #[test]
    fn ticket_names_parse_only_in_the_exact_shape() {
        let parsed = parse_lifecycle_ticket_name("19.17.42.99.3").unwrap();
        assert_eq!(
            parsed.key,
            LifecycleTicketKey {
                deadline_ns: 19,
                enqueue_ns: 17,
                pid: 42,
                sequence: 3
            }
        );
        assert_eq!(parsed.process_start, 99);
        assert_eq!(lifecycle_ticket_file_name(parsed.key, 99), "19.17.42.99.3");
        for invalid in [
            "17.42.99.3",
            "19.17.42.99.3.1",
            "19.17.0.99.3",
            "x.17.42.99.3",
            ".DS_Store",
        ] {
            assert!(parse_lifecycle_ticket_name(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn adoption_claim_blocks_cleanup_claim() {
        lifecycle_claim_contends_in_order("adoption", "cleanup");
    }

    #[test]
    fn cleanup_claim_blocks_adoption_claim() {
        lifecycle_claim_contends_in_order("cleanup", "adoption");
    }

    #[test]
    fn session_commit_claims_are_exclusive_per_session_and_independent_between_sessions() {
        let repository = tempfile::tempdir().unwrap();
        let held = try_acquire_session_commit_lock(repository.path(), 42).unwrap();
        let busy = try_acquire_session_commit_lock(repository.path(), 42).unwrap_err();
        assert_eq!(busy.kind(), io::ErrorKind::WouldBlock);
        let independent = try_acquire_session_commit_lock(repository.path(), 43).unwrap();

        drop(held);
        try_acquire_session_commit_lock(repository.path(), 42).unwrap();
        drop(independent);
    }

    #[test]
    fn lifecycle_claim_times_out_with_a_retry_instruction() {
        let repository = tempfile::tempdir().unwrap();
        let _held = acquire_repository_lifecycle_lock(repository.path()).unwrap();

        let error = acquire_repository_lifecycle_lock_with_wait(
            repository.path(),
            Duration::from_millis(10),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(error.to_string().contains("retry this command"));
    }

    #[cfg(unix)]
    #[test]
    fn lifecycle_claim_aliases_the_same_canonical_primary_repository() {
        let holder = tempfile::tempdir().unwrap();
        let repository = holder.path().join("repository");
        let alias = holder.path().join("repository-alias");
        std::fs::create_dir(&repository).unwrap();
        std::os::unix::fs::symlink(&repository, &alias).unwrap();

        assert_eq!(
            repository_lifecycle_lock_path(&repository).unwrap(),
            repository_lifecycle_lock_path(&alias).unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn lifecycle_claim_refuses_a_symlink_lockfile_without_touching_its_target() {
        let repository = tempfile::tempdir().unwrap();
        let path = repository_lifecycle_lock_path(repository.path()).unwrap();
        let target = repository.path().join("outside-lock-target");
        std::fs::write(&target, b"preserve target").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();

        assert!(acquire_repository_lifecycle_lock(repository.path()).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"preserve target");
    }
}
