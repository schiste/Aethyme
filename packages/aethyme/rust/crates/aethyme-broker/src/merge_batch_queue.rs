//! Hand off one exact batch to processes that were already competing for a
//! merge verification slot. The queue state is advisory until normal exact
//! batch admission and gates succeed.

use super::{BatchMember, BatchRequest, MAX_BATCH_MEMBERS};
use crate::file_lock::{ExclusiveFileLock, host_monotonic_ns};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[path = "merge_batch_queue/admit.rs"]
mod admit;
#[path = "merge_batch_queue/claim.rs"]
mod claim;
#[path = "merge_batch_queue/files.rs"]
mod files;
#[path = "merge_batch_queue/journal.rs"]
mod journal;
#[path = "merge_batch_queue/reap.rs"]
mod reap;
#[path = "merge_batch_queue/selection.rs"]
mod selection;
#[path = "merge_batch_queue/waiter.rs"]
mod waiter;

use files::queue_file;
use files::read_state;
use selection::select_members;

const MAX_WAITERS: usize = 128;

const MAX_PATHS: usize = 128;

const MAX_PATH_BYTES: usize = 16 * 1024;

const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;

const CLAIM_DEADLINE: Duration = Duration::from_millis(50);

/// The shortest a follower waits for a live leader. The real bound comes from
/// the gate policy ([`follow_deadline`]).
const FOLLOW_DEADLINE: Duration = Duration::from_secs(30 * 60);

/// How long a follower keeps waiting for a leader that is still alive: as
/// long as the leader's verification can take when every gate waits as long
/// as admission allows and then runs to its longest deadline
/// ([`crate::gates::longest_verification_seconds`]), and never less than
/// [`FOLLOW_DEADLINE`]. A leader waiting for a busy build cache is within its
/// bounds; giving up on it made every member verify the same tree again.
/// Without a readable policy the floor applies.
pub(super) fn follow_deadline(gates: Option<&[crate::gates::Gate]>) -> Duration {
    gates
        .map(|gates| Duration::from_secs(crate::gates::longest_verification_seconds(gates)))
        .unwrap_or_default()
        .max(FOLLOW_DEADLINE)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Waiter {
    ticket: String,
    pid: i32,
    started: u64,
    ready_at: u128,
    coordinator: i64,
    base: String,
    member: BatchMember,
    paths: Vec<String>,
    bypass_cache: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub coordinator: i64,
    pub verifier: i64,
    pub base: String,
    pub members: Vec<BatchMember>,
    pub candidate: String,
    pub tree: String,
    pub gates: serde_json::Value,
}

#[derive(Clone, Serialize, Deserialize)]
struct Claim {
    leader: Waiter,
    members: Vec<Waiter>,
    // None while the leader holds the verification slot.
    result: Option<Completion>,
}

#[derive(Clone, Serialize, Deserialize)]
enum Completion {
    Verified(Receipt),
    Fallback,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    boot_id: String,
    // Append order is admission order, even when processes share a clock tick.
    waiters: Vec<Waiter>,
    claims: Vec<Claim>,
}

pub(super) struct Ticket {
    directory: PathBuf,
    boot_id: String,
    waiter: Waiter,
    marker: Option<tempfile::NamedTempFile>,
    registered: Cell<bool>,
    observed: RefCell<Option<QueueSnapshot>>,
}

// Persist atomically replaces the state file. Holding the previously read
// inode open ensures its identity cannot be recycled between observations.
struct QueueSnapshot {
    _file: File,
    generation: QueueGeneration,
    claim: Option<Claim>,
}

#[derive(PartialEq, Eq)]
struct QueueGeneration {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    modified: std::time::SystemTime,
    bytes: u64,
}

pub(super) enum Admission {
    Single,
    Leader(BatchRequest),
    Follower,
}

enum Handoff {
    Pending,
    Verified(Receipt),
    Fallback,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        // Withdraw independently of the metadata lock. A submit falling
        // back to individual work must stop being claimable immediately.
        if let Some(marker) = self.marker.take()
            && let Err(error) = marker.close()
            && error.kind() != io::ErrorKind::NotFound
        {
            crate::warn_unrecorded("withdraw submit batch waiter marker", Err::<(), _>(error));
        }
        if !self.registered.get() {
            return;
        }
        let withdrawal = self.edit(Duration::ZERO, false, |state| {
            state
                .waiters
                .retain(|other| other.ticket != self.waiter.ticket);
            if let Some(claim) = state
                .claims
                .iter_mut()
                .find(|claim| claim.result.is_none() && claim.members.contains(&self.waiter))
            {
                claim.result = Some(Completion::Fallback);
            }
            // The receipt is kept until the other processes consume it.
            // Dropping a ticket in a still-live process must count as leaving.
            for claim in &mut state.claims {
                claim
                    .members
                    .retain(|other| other.ticket != self.waiter.ticket);
            }
            state.reap(&self.directory);
        });
        // An active editor will reap the removed marker on its next edit.
        if let Err(error) = withdrawal
            && error.kind() != io::ErrorKind::WouldBlock
        {
            crate::warn_unrecorded("record withdrawn submit batch waiter", Err::<(), _>(error));
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    fn enqueue(root: &Path, session: i64, target: &str) -> Ticket {
        Ticket::enqueue(
            root,
            1,
            BatchMember {
                session_id: session,
                head: session.to_string(),
            },
            "base",
            &[target.into()],
            false,
        )
        .unwrap()
    }

    fn fixture() -> tempfile::TempDir {
        crate::host_boot::set_boot_id_for_tests(Some("test-boot"));
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_reused_process_witness_from_a_previous_boot_cannot_join() {
        let root = fixture();
        let first = enqueue(root.path(), 1, "a");
        assert!(first.waiter.alive(&first.directory));
        crate::host_boot::set_boot_id_for_tests(Some("next-boot"));
        let second = enqueue(root.path(), 2, "b");
        assert!(first.has_claim().is_err());
        assert!(!first.waiter.alive(&first.directory));
        assert!(matches!(
            second.admit(host_monotonic_ns()).unwrap(),
            Admission::Single
        ));
    }

    #[test]
    fn unchanged_observations_keep_the_snapshot_and_new_generation_is_read() {
        let root = fixture();
        let first = enqueue(root.path(), 1, "a");
        assert!(!first.has_claim().unwrap());
        let fd = first.observed.borrow().as_ref().unwrap()._file.as_raw_fd();
        for _ in 0..10 {
            assert!(!first.has_claim().unwrap());
            assert_eq!(
                first.observed.borrow().as_ref().unwrap()._file.as_raw_fd(),
                fd
            );
        }
        let second = enqueue(root.path(), 2, "b");
        assert!(matches!(
            first.admit(host_monotonic_ns()).unwrap(),
            Admission::Leader(_)
        ));
        assert!(second.has_claim().unwrap());
        assert!(first.has_claim().unwrap());
        assert_ne!(
            first.observed.borrow().as_ref().unwrap()._file.as_raw_fd(),
            fd
        );
        std::fs::write(first.directory.join("state.json"), "invalid JSON").unwrap();
        assert!(first.has_claim().is_err());
        assert!(first.observed.borrow().is_none());
    }

    #[test]
    fn an_arrival_after_the_cutoff_cannot_join_even_before_claim_publication() {
        let root = fixture();
        let first = enqueue(root.path(), 1, "a");
        let cutoff = host_monotonic_ns();
        let late = enqueue(root.path(), 2, "b");
        assert!(late.waiter.ready_at > cutoff);
        assert!(matches!(first.admit(cutoff).unwrap(), Admission::Single));
        assert!(!late.has_claim().unwrap());
    }

    #[test]
    fn a_solo_fallback_withdraws_even_when_scheduler_lock_is_busy() {
        let root = fixture();
        let first = enqueue(root.path(), 1, "a");
        let second = enqueue(root.path(), 2, "b");
        let lock = ExclusiveFileLock::try_acquire(
            queue_file(&first.directory.join("lock"), true).unwrap(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            second.admit(host_monotonic_ns()).err().unwrap().kind(),
            io::ErrorKind::WouldBlock
        );
        let marker = second.directory.join(&second.waiter.ticket);
        drop(second);
        assert!(!marker.exists());
        drop(lock);
        assert!(matches!(
            first.admit(host_monotonic_ns()).unwrap(),
            Admission::Single
        ));
    }

    /// A leader still waiting for a busy build cache is within its bounds:
    /// its followers keep following it, past the old fixed half hour when the
    /// gate policy lets one verification take longer, and take its receipt
    /// when it finishes instead of verifying the same tree again.
    #[test]
    fn a_follower_keeps_following_a_live_leader_until_the_policy_deadline() {
        let root = fixture();
        let leader = enqueue(root.path(), 1, "a");
        let follower = enqueue(root.path(), 2, "b");
        let Admission::Leader(request) = leader.admit(host_monotonic_ns()).unwrap() else {
            panic!("the coordinator did not lead a two-member batch");
        };
        // Still pending at a short deadline: the follower waits all of it.
        let started = Instant::now();
        assert!(follower.follow(Duration::from_millis(400)).is_none());
        assert!(started.elapsed() >= Duration::from_millis(400));
        let following = std::thread::spawn(move || follower.follow(Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            !following.is_finished(),
            "the follower gave up on a live leader"
        );
        let receipt = Receipt {
            coordinator: 1,
            verifier: 1,
            base: request.base.clone(),
            members: request.members.clone(),
            candidate: "candidate".into(),
            tree: "tree".into(),
            gates: serde_json::Value::Null,
        };
        assert!(leader.complete(Some(receipt)).unwrap().is_some());
        let followed = following.join().unwrap();
        assert!(
            followed.is_some_and(|receipt| receipt.members == request.members),
            "the follower did not take the leader's receipt"
        );

        // The deadline comes from the policy: a workspace gate that may wait
        // 7500 s for its cache (and 300 s for a slot), again on each of its
        // two allowed re-queues, and run 2400 s at up to three times load
        // keeps followers for its whole bound, far past the old 30 minutes.
        let gates = crate::gates::parse_gates(
            "[[gate]]\nname='workspace'\ncommand='true'\ncost=3\ntimeout_seconds=2400\nresource_wait_seconds=7500\n",
        )
        .unwrap();
        assert_eq!(
            follow_deadline(Some(&gates)),
            Duration::from_secs(900 + 3 * (7500 + 300) + 7200)
        );
        assert_eq!(follow_deadline(None), FOLLOW_DEADLINE);
        assert_eq!(follow_deadline(Some(&[])), FOLLOW_DEADLINE);
    }
}
