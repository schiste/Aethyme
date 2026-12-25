//! Who is waiting on which broker lock or lease right now (#494).
//!
//! A broker command that blocks on a contested lock already says so on its
//! own stderr. Another terminal saw nothing: `broker status` could not tell a
//! session queued behind a lock from one that hung. Each contended wait now
//! keeps one small record under `.aethyme/run/waits/` for as long as it waits,
//! and `broker status` lists them.
//!
//! Records are files, not database rows, for the same reasons as
//! `submit_progress`: they describe a process that is running right now, they
//! must be readable while the broker database is the contested resource, and
//! a waiter killed mid-wait leaves a record whose PID is dead -- reported as
//! `alive: false` -- rather than a row a migration has to understand.

use crate::clock::epoch_ms;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod describe;
mod listing;
mod prune;
mod registration;

pub(crate) use describe::describe;
pub(crate) use listing::current_session_waiters;
pub use listing::current_waiters;
#[cfg(test)]
use listing::current_with;
use prune::prune_gone;

/// What a waiter is blocked on.
pub(crate) const WAIT_COORDINATED_WRITE_LOCK: &str = "coordinated_write_lock";

pub(crate) const WAIT_GATE_OWNER_LOCK: &str = "gate_owner_lock";

pub(crate) const WAIT_LEASE: &str = "lease";

fn waits_dir(main_root: &Path) -> PathBuf {
    main_root.join(".aethyme/run/waits")
}

/// One wait as the waiting process records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitRecord {
    pub pid: i64,
    /// The waiting session, when the wait runs on behalf of one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<i64>,
    /// `coordinated_write_lock`, `gate_owner_lock` or `lease`.
    pub kind: String,
    /// The lock or lease waited for: a repository, a gate and scope, a path.
    pub resource: String,
    /// The holder as last observed, e.g. `session 812 for 3m10s`.
    pub holder: String,
    pub started_at_ms: i64,
}

/// One wait as `broker status` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CurrentWaiter {
    pub pid: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<i64>,
    pub kind: String,
    pub resource: String,
    pub holder: String,
    pub waited_ms: i64,
    /// False when the waiting process is gone: a killed waiter's record.
    pub alive: bool,
}

/// The record of one wait in this process. Dropping it removes the record,
/// so only a killed waiter leaves one behind.
pub(crate) struct WaitRegistration {
    path: PathBuf,
    record: WaitRecord,
}

static NEXT_WAIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Drop for WaitRegistration {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Warning: cannot remove lock wait record: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_is_listed_while_it_lasts_and_removed_when_it_ends() {
        let root = tempfile::tempdir().unwrap();
        let mut wait = WaitRegistration::start(
            root.path(),
            Some(812),
            WAIT_LEASE,
            "src/lib.rs",
            "held by session 700 (lease age 4m)",
        );
        let waiters = current_waiters(root.path(), epoch_ms());
        assert_eq!(waiters.len(), 1);
        assert_eq!(waiters[0].session_id, Some(812));
        assert_eq!(waiters[0].kind, WAIT_LEASE);
        assert_eq!(waiters[0].resource, "src/lib.rs");
        assert!(waiters[0].alive, "this process is the waiter");

        wait.update_holder("held by session 701 (lease age 1s)");
        let waiters = current_waiters(root.path(), epoch_ms());
        assert_eq!(waiters[0].holder, "held by session 701 (lease age 1s)");

        drop(wait);
        assert!(current_waiters(root.path(), epoch_ms()).is_empty());
    }

    #[test]
    fn a_killed_waiter_is_reported_as_gone_and_waits_sort_longest_first() {
        let root = tempfile::tempdir().unwrap();
        let dir = waits_dir(root.path());
        std::fs::create_dir_all(&dir).unwrap();
        for (pid, started) in [(41, 9_000), (42, 1_000)] {
            let record = WaitRecord {
                pid,
                session_id: None,
                kind: WAIT_COORDINATED_WRITE_LOCK.into(),
                resource: "schiste/aethyme".into(),
                holder: "operation 7 (session 3)".into(),
                started_at_ms: started,
            };
            std::fs::write(
                dir.join(format!("{pid}-1.json")),
                serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
        }
        std::fs::write(dir.join("junk.json"), b"not json").unwrap();
        let waiters = current_with(root.path(), 10_000, None, |pid| pid == 41);
        assert!(
            dir.join("42-1.json").exists(),
            "status never removes a record"
        );
        assert_eq!(
            waiters
                .iter()
                .map(|w| (w.pid, w.waited_ms, w.alive))
                .collect::<Vec<_>>(),
            vec![(42, 9_000, false), (41, 1_000, true)]
        );
        assert_eq!(
            describe(&waiters[0]),
            "process 42 waiting 9s for the coordinated write lock on schiste/aethyme: \
             operation 7 (session 3) -- process gone"
        );
    }

    #[test]
    fn the_next_waiter_removes_the_records_of_gone_waiters_only() {
        let root = tempfile::tempdir().unwrap();
        let dir = waits_dir(root.path());
        std::fs::create_dir_all(&dir).unwrap();
        for pid in [41, 42] {
            let record = WaitRecord {
                pid,
                session_id: None,
                kind: WAIT_LEASE.into(),
                resource: "src/lib.rs".into(),
                holder: "held by session 700".into(),
                started_at_ms: 1_000,
            };
            std::fs::write(
                dir.join(format!("{pid}-1.json")),
                serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
        }
        std::fs::write(dir.join("junk.json"), b"not json").unwrap();
        prune_gone(&dir, |pid| pid == 41);
        assert!(dir.join("41-1.json").exists(), "a live waiter is kept");
        assert!(!dir.join("42-1.json").exists(), "a gone waiter is removed");
        assert!(
            dir.join("junk.json").exists(),
            "only parsed records are touched"
        );
    }
}
